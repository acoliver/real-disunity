//! The one-texel textures the engine lends as neutral inputs.
use super::EnginePlaceholder;
use worldrunner_render_gpu::census::{ResourceClass, Tracked};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_gpu::texture::UploadError;
use worldrunner_render_post::FrameError;

impl EnginePlaceholder {
    /// The texture of this placeholder, with its texel written. Rgba8 placeholders go through
    /// the stock upload; the zero placeholders are made here in their own formats.
    pub(super) fn create(
        self,
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
    ) -> Result<Tracked<wgpu::Texture>, FrameError> {
        use wgpu::TextureDimension::{D2, D3};
        use wgpu::TextureFormat::{R8Unorm, R16Float, Rg8Unorm};
        match self {
            Self::White => {
                crate::upload::placeholder_texture(device, authority).map_err(upload_error)
            }
            Self::Black => texel(device, authority, [0, 0, 0, 255]),
            Self::FlatNormal => texel(device, authority, [128, 128, 255, 255]),
            Self::ZeroR16Float => zero(device, authority, R16Float, D2),
            Self::ZeroR8 => zero(device, authority, R8Unorm, D2),
            Self::ZeroRg8 => zero(device, authority, Rg8Unorm, D2),
            Self::ZeroRg8Volume => zero(device, authority, Rg8Unorm, D3),
        }
    }
}

fn texel(
    device: &wgpu::Device,
    authority: &SubmissionAuthority,
    texel: [u8; 4],
) -> Result<Tracked<wgpu::Texture>, FrameError> {
    crate::upload::texel_texture(device, authority, "engine placeholder", texel)
        .map_err(upload_error)
}

fn upload_error(error: UploadError) -> FrameError {
    match error {
        UploadError::Memory(refusal) => FrameError::Memory(refusal),
        error => FrameError::FeaturePreparation {
            feature: "engine placeholder",
            reason: error.to_string(),
        },
    }
}

/// A 1x1x1 texture of `format` whose one texel is all zero bits, which is 0 in every channel
/// of the unorm and float formats the placeholders use.
fn zero(
    device: &wgpu::Device,
    authority: &SubmissionAuthority,
    format: wgpu::TextureFormat,
    dimension: wgpu::TextureDimension,
) -> Result<Tracked<wgpu::Texture>, FrameError> {
    let size = wgpu::Extent3d {
        width: 1,
        height: 1,
        depth_or_array_layers: 1,
    };
    let texture = authority.census().create_texture(
        device,
        "engine placeholder",
        ResourceClass::Texture,
        &wgpu::TextureDescriptor {
            label: Some("engine placeholder"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
    )?;
    let block = format
        .block_copy_size(None)
        .expect("a color format has a texel size");
    authority.write_texture(
        texture.as_image_copy(),
        &vec![0; block as usize],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(block),
            rows_per_image: Some(1),
        },
        size,
    );
    Ok(texture)
}
