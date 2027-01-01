use std::borrow::Cow;

use worldrunner_render_gpu::texture::TextureKind;

use crate::error::ProgramError;

/// What an upload of a source texture holds: `faces` layers or cube faces, each of `size` with
/// `mips` levels.
#[derive(Clone, Copy)]
pub(super) struct SourceShape {
    pub(super) kind: TextureKind,
    pub(super) size: [u32; 2],
    pub(super) faces: u32,
    pub(super) mips: u32,
}

impl SourceShape {
    /// Checks that `bytes` hold every face in a color format, and returns the bytes of one face.
    pub(super) fn validate(
        self,
        format: wgpu::TextureFormat,
        bytes: &[u8],
    ) -> Result<usize, ProgramError> {
        let block = format
            .block_copy_size(None)
            .filter(|_| !format.is_depth_stencil_format() && !format.is_multi_planar_format())
            .ok_or_else(|| ProgramError::Gpu(format!("{format:?} is not a color format")))?;
        let face_len = chain_len(format, self, block);
        let needed = face_len * self.faces as usize;
        if bytes.len() != needed {
            return Err(ProgramError::TextureData {
                size: self.size,
                format,
                needed,
                given: bytes.len(),
            });
        }
        Ok(face_len)
    }
}

/// The bytes, extended with zeros to a multiple of four as buffer copies require.
pub(super) fn padded(bytes: &[u8]) -> Cow<'_, [u8]> {
    if bytes.len().is_multiple_of(4) {
        return Cow::Borrowed(bytes);
    }
    let mut owned = bytes.to_vec();
    owned.resize(bytes.len().next_multiple_of(4), 0);
    Cow::Owned(owned)
}

/// The bytes of one face's levels, base level first, each tightly packed in blocks of `block`.
fn chain_len(format: wgpu::TextureFormat, shape: SourceShape, block: u32) -> usize {
    let (block_width, block_height) = format.block_dimensions();
    let level = |side: u32, level: u32| side.checked_shr(level).unwrap_or(0).max(1);
    (0..shape.mips)
        .map(|mip| {
            level(shape.size[0], mip).div_ceil(block_width) as usize
                * level(shape.size[1], mip).div_ceil(block_height) as usize
                * block as usize
        })
        .sum()
}
