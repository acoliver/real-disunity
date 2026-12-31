//! Schedules "temporal mask dilate": a fullscreen pass at the internal extent `R` that writes the
//! per-slot prepared mask, the 3x3 maximum per channel of the producer mask, see `taa_mask.wgsl`.
//! It exists only when the frame targets carry a producer mask.
use crate::{PostError, Stage, StageId, StageTarget, TEMPORAL_MASK_FORMAT};
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};

/// Stage name.
pub const STAGE: &str = "temporal mask dilate";

/// The pass reading `mask` (a [`TEMPORAL_MASK_FORMAT`] view at `size`) and the prepared mask
/// texture it writes. The caller keeps the texture alive with the stage set.
pub fn stage(
    device: &wgpu::Device,
    census: &MemoryCensus,
    mask: &wgpu::TextureView,
    size: [u32; 2],
) -> Result<(Stage, Tracked<wgpu::Texture>), PostError> {
    let out = census
        .create_texture(
            device,
            "temporal prepared mask",
            ResourceClass::RenderTarget,
            &wgpu::TextureDescriptor {
                label: Some("temporal prepared mask"),
                size: crate::targets::extent(size),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: TEMPORAL_MASK_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
        )
        .map_err(PostError::from)?;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(STAGE),
        source: wgpu::ShaderSource::Wgsl(include_str!("taa_mask.wgsl").into()),
    });
    let pipeline = crate::fullscreen_pipeline::build(
        device,
        &module,
        STAGE,
        "dilate",
        &[],
        &[Some(TEMPORAL_MASK_FORMAT.into())],
    );
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(STAGE),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(mask),
        }],
    });
    let target = StageTarget::Texture(out.create_view(&wgpu::TextureViewDescriptor::default()));
    let stage = Stage::fullscreen(StageId::new(STAGE, 0), &pipeline, &[&group], target);
    Ok((stage, out))
}

#[cfg(test)]
thread_local! {
    static MASKING: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Whether frame targets of a temporal reconstruction carry a mask: always in production.
pub(crate) fn masks_enabled() -> bool {
    #[cfg(test)]
    let on = MASKING.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let on = true;
    on
}

/// While alive, chains built on this thread have no mask, so the shader reads none: the path
/// before masks existed. A test measures it next to the masked path on the same device.
#[cfg(test)]
pub(crate) struct WithoutMasks;

#[cfg(test)]
impl WithoutMasks {
    pub(crate) fn new() -> Self {
        MASKING.with(|m| m.set(false));
        Self
    }
}

#[cfg(test)]
impl Drop for WithoutMasks {
    fn drop(&mut self) {
        MASKING.with(|m| m.set(true));
    }
}
