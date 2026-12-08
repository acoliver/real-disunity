use miniz_oxide::inflate::{
    TINFLStatus,
    core::{
        DecompressorOxide, TINFL_LZ_DICT_SIZE, decompress,
        inflate_flags::{TINFL_FLAG_HAS_MORE_INPUT, TINFL_FLAG_PARSE_ZLIB_HEADER},
    },
};

use super::{
    GltfError,
    image_headers::PngHeader,
    images::ImageInput,
    limits::{Budget, IMAGE_SCRATCH_BYTES},
};

pub(super) struct Scanlines {
    inflater: DecompressorOxide,
    window: Vec<u8>,
    written: usize,
    expected: usize,
    ended: bool,
}

impl Scanlines {
    pub(super) fn new(
        header: &PngHeader,
        input: &ImageInput<'_>,
        scratch_limit: usize,
    ) -> Result<Self, GltfError> {
        let expected = expected_bytes(header)
            .ok_or_else(|| input.error("PNG scanline byte count overflow"))?;
        let mut window =
            Budget::new(IMAGE_SCRATCH_BYTES, scratch_limit).capacity(TINFL_LZ_DICT_SIZE)?;
        window.resize(TINFL_LZ_DICT_SIZE, 0);
        Ok(Self {
            inflater: DecompressorOxide::new(),
            window,
            written: 0,
            expected,
            ended: false,
        })
    }

    pub(super) fn idat(&mut self, mut bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.is_empty() {
            return Ok(());
        }
        if self.ended {
            return Err("bytes after PNG zlib stream");
        }
        loop {
            let (status, read, written) = decompress(
                &mut self.inflater,
                bytes,
                &mut self.window,
                self.written % TINFL_LZ_DICT_SIZE,
                TINFL_FLAG_PARSE_ZLIB_HEADER | TINFL_FLAG_HAS_MORE_INPUT,
            );
            bytes = &bytes[read..];
            self.written = self
                .written
                .checked_add(written)
                .filter(|&n| n <= self.expected)
                .ok_or("too many PNG scanline bytes")?;
            match status {
                TINFLStatus::Done if bytes.is_empty() => {
                    self.ended = true;
                    return Ok(());
                }
                TINFLStatus::Done => return Err("bytes after PNG zlib stream"),
                TINFLStatus::NeedsMoreInput if bytes.is_empty() => return Ok(()),
                TINFLStatus::HasMoreOutput if read != 0 || written != 0 => (),
                TINFLStatus::Adler32Mismatch => return Err("invalid PNG zlib Adler-32"),
                _ => return Err("invalid PNG zlib stream"),
            }
        }
    }

    pub(super) fn finish(&self) -> Result<(), &'static str> {
        if !self.ended {
            return Err("incomplete PNG zlib stream");
        }
        if self.written != self.expected {
            return Err("too few PNG scanline bytes");
        }
        Ok(())
    }
}

fn expected_bytes(header: &PngHeader) -> Option<usize> {
    // An Adam7 pass describes a subimage with its own byte padding and row filters.
    const ADAM7: [[usize; 4]; 7] = [
        [0, 0, 8, 8],
        [4, 0, 8, 8],
        [0, 4, 4, 8],
        [2, 0, 4, 4],
        [0, 2, 2, 4],
        [1, 0, 2, 2],
        [0, 1, 1, 2],
    ];
    let passes: &[_] = if header.interlaced {
        &ADAM7
    } else {
        &[[0, 0, 1, 1]]
    };
    let pixel_bits = header.depth as usize * header.color.samples();
    passes.iter().try_fold(0_usize, |total, &[x, y, dx, dy]| {
        let width = (header.width as usize).saturating_sub(x).div_ceil(dx);
        let height = (header.height as usize).saturating_sub(y).div_ceil(dy);
        if width == 0 || height == 0 {
            return Some(total);
        }
        let row = width.checked_mul(pixel_bits)?.div_ceil(8).checked_add(1)?;
        total.checked_add(row.checked_mul(height)?)
    })
}
