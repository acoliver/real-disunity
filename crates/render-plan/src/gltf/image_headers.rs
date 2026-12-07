use super::limits::{IMAGE_SCRATCH_BYTES, check_limit};
use super::{GltfError, images::ImageInput};

// Fixed decoder tables, stream buffers, and PNG's inflater history.
const CODEC_OVERHEAD: usize = 128 * 1024;

pub(super) fn checked_scratch(size: Option<usize>, limit: usize) -> Result<usize, GltfError> {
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
