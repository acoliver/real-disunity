//! The buffers and textures a post chain owns for its stages: fixed history and configuration
//! buffers made once, and the sized allocations of each build.
use crate::PostError;
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};

/// Opaque caller-authored ABI. The chain allocates these once; resize never resets history.
#[derive(Clone, Debug)]
pub struct BufferSpec<'a> {
    pub label: &'a str,
    pub size: u64,
    pub usage: wgpu::BufferUsages,
    pub initial: &'a [u8],
}

/// Explicit owner for fixed history/config buffers and stage-local sized allocations.
#[derive(Default, Debug)]
pub struct Resources {
    pub buffers: Vec<Tracked<wgpu::Buffer>>,
    pub textures: Vec<Tracked<wgpu::Texture>>,
    /// Constant inputs bound in place of absent ones, held so the census counts them.
    pub(crate) fallbacks: Vec<Tracked<wgpu::Texture>>,
}

impl Resources {
    pub(crate) fn texture_view(
        &mut self,
        device: &wgpu::Device,
        census: &MemoryCensus,
        label: &str,
        size: [u32; 2],
        format: wgpu::TextureFormat,
    ) -> Result<wgpu::TextureView, crate::PostError> {
        let texture =
            crate::targets::color_texture_with_census(device, census, label, size, format)?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.textures.push(texture);
        Ok(view)
    }

    pub fn new(
        device: &wgpu::Device,
        census: &MemoryCensus,
        specs: &[BufferSpec<'_>],
    ) -> Result<Self, PostError> {
        let mut resources = Self::default();
        for spec in specs {
            if spec.size == 0
                || spec.size > device.limits().max_buffer_size
                || u64::try_from(spec.initial.len()).unwrap_or(u64::MAX) > spec.size
                || spec.size % wgpu::COPY_BUFFER_ALIGNMENT != 0
            {
                return Err(PostError::BufferSize(spec.size));
            }
            let buffer = if spec.initial.is_empty() {
                census
                    .create_buffer(
                        device,
                        spec.label,
                        ResourceClass::Uniform,
                        &wgpu::BufferDescriptor {
                            label: Some(spec.label),
                            size: spec.size,
                            usage: spec.usage,
                            mapped_at_creation: false,
                        },
                    )
                    .map_err(PostError::from)?
            } else {
                let mut bytes = vec![
                    0;
                    usize::try_from(spec.size)
                        .map_err(|_| PostError::BufferSize(spec.size))?
                ];
                bytes[..spec.initial.len()].copy_from_slice(spec.initial);
                census
                    .create_buffer_init(
                        device,
                        spec.label,
                        ResourceClass::Uniform,
                        &wgpu::util::BufferInitDescriptor {
                            label: Some(spec.label),
                            contents: &bytes,
                            usage: spec.usage,
                        },
                    )
                    .map_err(PostError::from)?
            };
            resources.buffers.push(buffer);
        }
        Ok(resources)
    }
}
