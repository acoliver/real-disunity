use super::limits::{IMAGE_SCRATCH_BYTES, check_limit};
use super::{GltfError, images::ImageInput};

pub(super) struct JpegFrame {
    pub width: u32,
    pub height: u32,
    pub components: usize,
    sampling: [usize; 2],
    progressive: bool,
}

impl JpegFrame {
    pub(super) fn check_scratch(&self, encoded: usize, limit: usize) -> Result<(), GltfError> {
        let [w, h] = [self.width as usize, self.height as usize];
        let [mcu_w, mcu_h] = self.sampling.map(|n| n * 8);
        let scratch = (|| {
            let padded_width = w.checked_next_multiple_of(mcu_w)?;
            let mcu_rows = h.div_ceil(mcu_h);
            // Every component is bounded by the largest sampling grid. Each sample plane
            // holds u8s; coefficient planes and rows hold i16s. Sequential decoding can
            // have the old row and its replacement live simultaneously. The MPSC worker
            // can queue a whole scan, so charge all rows even when it runs synchronously.
            let row = padded_width
                .checked_mul(mcu_h)?
                .checked_mul(self.components)?;
            let planes = row.checked_mul(mcu_rows)?;
            let coefficients = if self.progressive {
                planes.checked_mul(2)?
            } else {
                row.checked_mul(4)?
            };
            let queued = planes
                .checked_mul(2)?
                .checked_add(mcu_rows.checked_mul(self.components)?.checked_mul(128)?)?;
            let output = w.checked_mul(h)?.checked_mul(self.components)?;
            let upsample = if self.components == 1 {
                0
            } else {
                // Cargo feature unification can enable one concurrent upsampling task per row.
                output
                    .checked_mul(self.sampling[0])?
                    .checked_add(h.checked_mul(self.components)?.checked_mul(32)?)?
            };
            // Encoded segment copies and the retained ICC segment list also occupy scratch.
            output
                .checked_add(planes)?
                .checked_add(coefficients)?
                .checked_add(queued)?
                .checked_add(upsample)?
                .checked_add(encoded.checked_mul(4)?)?
                .checked_add(CODEC_OVERHEAD)
        })();
        checked_scratch(scratch, limit).map(|_| ())
    }
}

// Fixed decoder tables, stream buffers, and PNG's inflater history.
const CODEC_OVERHEAD: usize = 128 * 1024;

fn checked_scratch(size: Option<usize>, limit: usize) -> Result<usize, GltfError> {
    let size = size
        .filter(|&n| isize::try_from(n).is_ok())
        .ok_or(GltfError::Limit {
            resource: IMAGE_SCRATCH_BYTES,
            limit,
        })?;
    check_limit(IMAGE_SCRATCH_BYTES, size, limit)?;
    Ok(size)
}

impl ImageInput<'_> {
    pub(super) fn jpeg_header(&self) -> Result<JpegFrame, GltfError> {
        let mut bytes = self
            .bytes
            .strip_prefix(&[0xff, 0xd8])
            .ok_or_else(|| self.error("missing JPEG SOI marker"))?;
        loop {
            let markers = bytes
                .strip_prefix(&[0xff])
                .ok_or_else(|| self.error("missing JPEG frame marker"))?;
            let marker = markers
                .iter()
                .position(|&byte| byte != 0xff)
                .ok_or_else(|| self.error("truncated JPEG marker"))?;
            let (&marker, rest) = markers[marker..]
                .split_first()
                .ok_or_else(|| self.error("truncated JPEG marker"))?;
            if matches!(marker, 0x00 | 0x01 | 0xd0..=0xda) {
                return Err(self.error("missing JPEG frame header"));
            }
            let (length, _) = rest
                .split_first_chunk::<2>()
                .ok_or_else(|| self.error("truncated JPEG segment length"))?;
            let length = usize::from(u16::from_be_bytes(*length));
            let segment = rest
                .get(2..length)
                .ok_or_else(|| self.error("invalid JPEG segment length"))?;
            if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
                return self.jpeg_frame(marker, segment);
            }
            bytes = &rest[length..];
        }
    }

    fn jpeg_frame(&self, marker: u8, segment: &[u8]) -> Result<JpegFrame, GltfError> {
        // jpeg-decoder 0.3.2 computes noninterleaved MCU row offsets in u16.
        const MAX_DIMENSION: u32 = 65_528;
        let Some((&[precision, h0, h1, w0, w1, components], descriptors)) =
            segment.split_first_chunk::<6>()
        else {
            return Err(self.error("truncated JPEG frame header"));
        };
        if !matches!(marker, 0xc0..=0xc2) || precision != 8 || !matches!(components, 1 | 3) {
            return Err(self.error("JPEG must be 8-bit DCT with one or three components"));
        }
        let components = usize::from(components);
        if descriptors.len() != components * 3 {
            return Err(self.error("invalid JPEG frame component table"));
        }
        let mut sampling = [1, 1];
        for [_, factors, _] in descriptors.as_chunks::<3>().0 {
            let factors = [usize::from(factors >> 4), usize::from(factors & 15)];
            if factors.iter().any(|n| !(1..=4).contains(n)) {
                return Err(self.error("invalid JPEG sampling factor"));
            }
            sampling = std::array::from_fn(|axis| sampling[axis].max(factors[axis]));
        }
        let width = u32::from(u16::from_be_bytes([w0, w1]));
        let height = u32::from(u16::from_be_bytes([h0, h1]));
        if width == 0 || height == 0 {
            return Err(self.error("empty JPEG dimensions"));
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(self.error(&format!("JPEG dimensions must not exceed {MAX_DIMENSION}")));
        }
        Ok(JpegFrame {
            width,
            height,
            components,
            sampling,
            progressive: marker == 0xc2,
        })
    }

    pub(super) fn png_header(&self) -> Result<PngHeader, GltfError> {
        const IHDR: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR";
        let data = self
            .bytes
            .strip_prefix(IHDR)
            .and_then(|bytes| bytes.first_chunk::<13>())
            .ok_or_else(|| self.error("missing PNG IHDR"))?;
        let &[
            w0,
            w1,
            w2,
            w3,
            h0,
            h1,
            h2,
            h3,
            depth,
            color,
            compression,
            filter,
            interlace,
        ] = data;
        let width = u32::from_be_bytes([w0, w1, w2, w3]);
        let height = u32::from_be_bytes([h0, h1, h2, h3]);
        if !(1..=i32::MAX as u32).contains(&width) || !(1..=i32::MAX as u32).contains(&height) {
            return Err(self.error("invalid PNG dimensions"));
        }
        let depth =
            png::BitDepth::from_u8(depth).ok_or_else(|| self.error("invalid PNG bit depth"))?;
        let color =
            png::ColorType::from_u8(color).ok_or_else(|| self.error("invalid PNG colour type"))?;
        if !valid_png_depth(color, depth) || compression != 0 || filter != 0 || interlace > 1 {
            return Err(self.error("invalid PNG IHDR fields"));
        }
        Ok(PngHeader {
            width,
            height,
            depth,
            color,
            interlaced: interlace == 1,
        })
    }
}

fn valid_png_depth(color: png::ColorType, depth: png::BitDepth) -> bool {
    use png::{BitDepth, ColorType};
    match color {
        ColorType::Grayscale => true,
        ColorType::Indexed => depth != BitDepth::Sixteen,
        _ => matches!(depth, BitDepth::Eight | BitDepth::Sixteen),
    }
}

pub(super) struct PngHeader {
    pub width: u32,
    pub height: u32,
    pub(super) depth: png::BitDepth,
    pub(super) color: png::ColorType,
    pub(super) interlaced: bool,
}

impl PngHeader {
    pub(super) fn decoder_limit(&self, limit: usize) -> Result<usize, GltfError> {
        const PNG_STREAM_OVERHEAD: usize = 512 * 1024;
        let width = self.width as usize;
        let channels = self.color.samples();
        let output_channels = match self.color {
            png::ColorType::Grayscale | png::ColorType::GrayscaleAlpha => 2,
            _ => 4,
        };
        let row = width.checked_mul(output_channels);
        let output = row.and_then(|n| n.checked_mul(self.height as usize));
        let packed_row = width
            .checked_mul(channels)
            .and_then(|n| n.checked_mul(self.depth as usize))
            .map(|bits| bits.div_ceil(8))
            .and_then(|n| n.checked_add(1));
        // The unfiltering buffer grows in steps and retains prior rows and inflate history.
        let unmetered = packed_row
            .and_then(|n| n.checked_mul(16))
            .and_then(|n| n.checked_add(PNG_STREAM_OVERHEAD));
        let reserved = checked_scratch(
            output.zip(unmetered).and_then(|(a, b)| a.checked_add(b)),
            limit,
        )?;
        checked_scratch(row.and_then(|n| n.checked_add(reserved)), limit)?;
        Ok(limit - reserved)
    }
}
