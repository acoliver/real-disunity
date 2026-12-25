//! The channel arrays that a set of decal materials binds.
use super::{
    ChannelPlan, DrawError, array_view, decal_sampler, extra_bindings, tracked_empty_texture,
};
use worldrunner_render_plan::RenderScene;

#[derive(Debug)]
pub(crate) struct Palette {
    /// The arrays behind `views`, held so that the census counts them while they are bound.
    pub(super) _textures: Vec<worldrunner_render_gpu::census::Tracked<wgpu::Texture>>,
    pub(super) materials: Vec<u32>,
    pub(super) views: Vec<wgpu::TextureView>,
    pub(super) sampler: wgpu::Sampler,
}

impl Palette {
    pub(super) fn empty(
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
    ) -> Result<Self, DrawError> {
        let texture = tracked_empty_texture(device, census)?;
        let view = array_view(&texture);
        Ok(Self {
            _textures: vec![texture],
            materials: Vec::new(),
            views: vec![view; 3 + extra_bindings(&device.limits()).count()],
            sampler: decal_sampler(device),
        })
    }

    pub(super) fn build(
        device: &wgpu::Device,
        authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
        scene: &RenderScene,
        materials: &[u32],
        channels: &[ChannelPlan; 3],
    ) -> Result<Self, DrawError> {
        let count = if extra_bindings(&device.limits()).next().is_some() {
            2
        } else {
            1
        };
        let mut textures = Vec::new();
        for array in 0..count {
            for channel in channels {
                textures.push(channel.texture(device, authority, scene, array)?);
            }
        }
        Ok(Self {
            materials: materials.to_vec(),
            views: textures.iter().map(|texture| array_view(texture)).collect(),
            _textures: textures,
            sampler: decal_sampler(device),
        })
    }
}
