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
        let padded = checked_scratch(
            w.checked_next_multiple_of(mcu_w)
                .zip(h.checked_next_multiple_of(mcu_h))
                .and_then(|(w, h)| w.checked_mul(h))
                .and_then(|n| n.checked_mul(self.components)),
            limit,
        )?;
        // Sample planes, pending 16-bit worker rows and, for progressive, resident coefficients.
        let plane_factor = if self.progressive { 5 } else { 3 };
        let scratch = w
            .checked_mul(h)
            .and_then(|n| n.checked_mul(self.components))
            .zip(padded.checked_mul(plane_factor))
            .and_then(|(a, b)| a.checked_add(b))
            .zip(encoded.checked_mul(4))
            .and_then(|(a, b)| a.checked_add(b))
            .and_then(|n| n.checked_add(CODEC_OVERHEAD));
        checked_scratch(scratch, limit).map(|_| ())
    }
}

// Fixed decoder tables, stream buffers, and PNG's inflater history.
const CODEC_OVERHEAD: usize = 128 * 1024;

fn checked_scratch(size: Option<usize>, limit: usize) -> Result<usize, GltfError> {
    let size = size.ok_or(GltfError::Limit {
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
        Ok(JpegFrame {
            width,
            height,
            components,
            sampling,
            progressive: marker == 0xc2,
        })
    }

    pub(super) fn reject_png_animation(&self) -> Result<(), GltfError> {
        let mut chunks = self
            .bytes
            .get(8..)
            .ok_or_else(|| self.error("truncated PNG signature"))?;
        while let Some((header, rest)) = chunks.split_first_chunk::<8>() {
            let (length, kind) = header.split_first_chunk::<4>().expect("PNG chunk header");
            if matches!(kind, b"acTL" | b"fcTL" | b"fdAT") {
                return Err(self.error("animated PNG is unsupported"));
            }
            if kind == b"IEND" {
                break;
            }
            let size = (u32::from_be_bytes(*length) as usize)
                .checked_add(4)
                .ok_or_else(|| self.error("PNG chunk length overflow"))?;
            chunks = rest
                .get(size..)
                .ok_or_else(|| self.error("truncated PNG chunk"))?;
        }
        Ok(())
    }
}

pub(super) fn png_scratch(info: &png::Info<'_>, limit: usize) -> Result<usize, GltfError> {
    let width = info.width as usize;
    let channels = info.color_type.samples();
    let output_channels = match info.color_type {
        png::ColorType::Grayscale | png::ColorType::GrayscaleAlpha => 2,
        _ => 4,
    };
    let output = width
        .checked_mul(info.height as usize)
        .and_then(|n| n.checked_mul(output_channels));
    let packed_row = width
        .checked_mul(channels)
        .and_then(|n| n.checked_mul(info.bit_depth as usize))
        .map(|bits| bits.div_ceil(8))
        .and_then(|n| n.checked_add(1));
    let internal = packed_row
        .zip(width.checked_mul(output_channels))
        .and_then(|(raw, output)| raw.checked_mul(4)?.checked_add(output))
        .and_then(|n| n.checked_add(CODEC_OVERHEAD));
    checked_scratch(
        output.zip(internal).and_then(|(a, b)| a.checked_add(b)),
        limit,
    )?;
    // Limit allocations the PNG library charges independently of the output buffer.
    limit
        .checked_sub(output.ok_or(GltfError::Limit {
            resource: IMAGE_SCRATCH_BYTES,
            limit,
        })?)
        .ok_or(GltfError::Limit {
            resource: IMAGE_SCRATCH_BYTES,
            limit,
        })
}
