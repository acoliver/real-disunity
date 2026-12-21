//! A display-format target and two reduced textures for ordered UI blur.
use std::collections::{BTreeMap, BTreeSet};
use wgpu::{self as gpu, util::DeviceExt};
use worldrunner_world_simulation::ui::presentation::UiBlur;

const FILTER_PASS_LABEL: &str = "UI back-buffer filter";
const FILTER_FORMAT: gpu::TextureFormat = gpu::TextureFormat::Rgba16Float;
const STRIDE_CACHE_LIMIT: usize = 32;

pub(super) struct BackBuffer {
    pub(super) view: gpu::TextureView,
    pub(super) composite: gpu::RenderPipeline,
    pub(super) size: [u32; 2],
    pub(super) format: gpu::TextureFormat,
    device: gpu::Device,
    census: worldrunner_render_gpu::census::MemoryCensus,
    _display: worldrunner_render_gpu::census::Tracked<gpu::Texture>,
    downsample: gpu::RenderPipeline,
    display_source: gpu::BindGroup,
    gaussian: gpu::RenderPipeline,
    linear_layout: gpu::BindGroupLayout,
    stride_layout: gpu::BindGroupLayout,
    sampler: gpu::Sampler,
    reduced: BTreeMap<u32, Reduced>,
    strides: BTreeMap<u32, [StrideGroup; 2]>,
    present_pipeline: gpu::RenderPipeline,
    present_source: gpu::BindGroup,
}

struct Reduced {
    views: [gpu::TextureView; 2],
    sources: [gpu::BindGroup; 2],
    _textures: [worldrunner_render_gpu::census::Tracked<gpu::Texture>; 2],
}

impl BackBuffer {
    pub(super) fn new(
        device: &gpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        size: [u32; 2],
        format: gpu::TextureFormat,
        material: &gpu::BindGroupLayout,
    ) -> Result<Self, worldrunner_render_gpu::census::MemoryRefusal> {
        let (display, view) = target(
            device,
            census,
            "UI back buffer",
            size,
            format,
            gpu::TextureUsages::COPY_SRC,
        )?;
        let module = device.create_shader_module(gpu::ShaderModuleDescriptor {
            label: Some("UI back-buffer filter"),
            source: gpu::ShaderSource::Wgsl(
                include_str!("../../shader/back_buffer_filter.wgsl").into(),
            ),
        });
        let sampler = device.create_sampler(&gpu::SamplerDescriptor {
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });
        let display_layout = image_layout(device, None);
        let linear_layout = image_layout(device, Some(gpu::SamplerBindingType::Filtering));
        let present_layout = image_layout(device, Some(gpu::SamplerBindingType::NonFiltering));
        let nearest = device.create_sampler(&gpu::SamplerDescriptor::default());
        let present_source = image_group(device, &present_layout, &view, Some(&nearest));
        let present_pipeline =
            fullscreen_pipeline(device, &module, "present", &[Some(&present_layout)], format);
        let stride_layout = device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
            label: Some("UI blur stride"),
            entries: &[entry(
                0,
                gpu::BindingType::Buffer {
                    ty: gpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            )],
        });
        let display_source = image_group(device, &display_layout, &view, None);
        let downsample = fullscreen_pipeline(
            device,
            &module,
            "downsample",
            &[Some(&display_layout)],
            FILTER_FORMAT,
        );
        let gaussian = fullscreen_pipeline(
            device,
            &module,
            "gaussian",
            &[Some(&linear_layout), Some(&stride_layout)],
            FILTER_FORMAT,
        );
        let composite =
            crate::renderer::overlay::build_blur(device, format, size, material, &linear_layout);
        Ok(Self {
            view,
            composite,
            size,
            format,
            device: device.clone(),
            census: census.clone(),
            _display: display,
            downsample,
            display_source,
            gaussian,
            linear_layout,
            stride_layout,
            sampler,
            reduced: BTreeMap::new(),
            strides: BTreeMap::new(),
            present_pipeline,
            present_source,
        })
    }

    pub(super) fn prepare(
        &mut self,
        filters: impl Iterator<Item = UiBlur>,
    ) -> Result<(), worldrunner_render_gpu::census::MemoryRefusal> {
        let mut needed = BTreeSet::new();
        let mut radii = BTreeSet::new();
        for filter in filters {
            needed.insert(divisor(filter));
            radii.insert(filter.radius_px.to_bits());
        }
        self.reduced.retain(|key, _| needed.contains(key));
        for key in needed {
            if self.reduced.contains_key(&key) {
                continue;
            }
            let size = self.size.map(|d| d.div_ceil(key));
            let created: Vec<_> = (0..2)
                .map(|_| {
                    target(
                        &self.device,
                        &self.census,
                        "reduced UI blur",
                        size,
                        FILTER_FORMAT,
                        gpu::TextureUsages::empty(),
                    )
                })
                .collect::<Result<_, _>>()?;
            let mut created = created.into_iter();
            let (first_texture, first_view) = created.next().expect("two reduced textures");
            let (second_texture, second_view) = created.next().expect("two reduced textures");
            let views = [first_view, second_view];
            let textures = [first_texture, second_texture];
            let sources = views.each_ref().map(|view| {
                image_group(&self.device, &self.linear_layout, view, Some(&self.sampler))
            });
            self.reduced.insert(
                key,
                Reduced {
                    views,
                    sources,
                    _textures: textures,
                },
            );
        }

        // The back buffer is replaced on resize, so exact radius bits identify the stride pair.
        let size = glam::UVec2::from(self.size).as_vec2();
        for &radius in &radii {
            self.strides.entry(radius).or_insert_with(|| {
                let stride = (f32::from_bits(radius) / 16.) / size;
                [
                    stride_group(
                        &self.device,
                        &self.census,
                        &self.stride_layout,
                        [stride.x, 0.],
                    ),
                    stride_group(
                        &self.device,
                        &self.census,
                        &self.stride_layout,
                        [0., stride.y],
                    ),
                ]
            });
        }
        // Animated radii can take many distinct values. Keep pairs needed by this frame,
        // but discard inactive pairs under pressure instead of keeping an unbounded history.
        if self.strides.len() > STRIDE_CACHE_LIMIT {
            self.strides.retain(|radius, _| radii.contains(radius));
        }
        Ok(())
    }

    pub(super) fn filter(
        &self,
        encoder: &mut gpu::CommandEncoder,
        filter: UiBlur,
    ) -> &gpu::BindGroup {
        #[cfg(test)]
        super::pass_counts::blur();
        let reduced = &self.reduced[&divisor(filter)];
        let [horizontal, vertical] = &self.strides[&filter.radius_px.to_bits()];
        let (horizontal, vertical) = (&horizontal.group, &vertical.group);
        fullscreen(
            encoder,
            FILTER_PASS_LABEL,
            &reduced.views[0],
            &self.downsample,
            &[&self.display_source],
        );
        fullscreen(
            encoder,
            FILTER_PASS_LABEL,
            &reduced.views[1],
            &self.gaussian,
            &[&reduced.sources[0], horizontal],
        );
        fullscreen(
            encoder,
            FILTER_PASS_LABEL,
            &reduced.views[0],
            &self.gaussian,
            &[&reduced.sources[1], vertical],
        );
        &reduced.sources[0]
    }

    pub(super) fn present(&self, encoder: &mut gpu::CommandEncoder, output: &gpu::TextureView) {
        // The output contract only promises a render attachment, including for swapchains.
        fullscreen(
            encoder,
            "UI back-buffer present",
            output,
            &self.present_pipeline,
            &[&self.present_source],
        );
    }
}

fn stride_group(
    device: &gpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    layout: &gpu::BindGroupLayout,
    [x, y]: [f32; 2],
) -> StrideGroup {
    let bytes = [x, y, 0., 0.].map(f32::to_le_bytes).concat();
    let buffer = device.create_buffer_init(&gpu::util::BufferInitDescriptor {
        label: Some("UI Gaussian stride"),
        contents: &bytes,
        usage: gpu::BufferUsages::UNIFORM,
    });
    let counted = census.track_owned(
        worldrunner_render_gpu::census::ResourceClass::Uniform,
        "UI Gaussian stride",
        buffer.size(),
    );
    StrideGroup {
        group: device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("UI Gaussian stride"),
            layout,
            entries: &[gpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        }),
        _counted: counted,
    }
}

/// A stride uniform bind group and the census count that releases when it drops.
#[derive(Clone, Debug)]
struct StrideGroup {
    group: gpu::BindGroup,
    _counted: worldrunner_render_gpu::census::CensusEntry,
}

impl PartialEq for StrideGroup {
    fn eq(&self, other: &Self) -> bool {
        self.group == other.group
    }
}

impl Eq for StrideGroup {}

fn divisor(filter: UiBlur) -> u32 {
    // Half resolution at unit UI scale for narrow kernels. Reduce in powers of two for
    // wider kernels to keep neighboring Gaussian taps near each other and bound scratch.
    let required = (2. / filter.scale.x).max(filter.radius_px / 16.);
    [2u16, 4, 8, 16, 32]
        .into_iter()
        .find(|&size| f32::from(size) >= required)
        .map_or(32, u32::from)
}

fn target(
    device: &gpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    label: &str,
    [width, height]: [u32; 2],
    format: gpu::TextureFormat,
    extra: gpu::TextureUsages,
) -> Result<
    (
        worldrunner_render_gpu::census::Tracked<gpu::Texture>,
        gpu::TextureView,
    ),
    worldrunner_render_gpu::census::MemoryRefusal,
> {
    let texture = census.create_texture(
        device,
        label,
        worldrunner_render_gpu::census::ResourceClass::RenderTarget,
        &gpu::TextureDescriptor {
            label: Some(label),
            size: gpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: gpu::TextureDimension::D2,
            format,
            usage: gpu::TextureUsages::RENDER_ATTACHMENT
                | gpu::TextureUsages::TEXTURE_BINDING
                | extra,
            view_formats: &[],
        },
    )?;
    let view = texture.create_view(&gpu::TextureViewDescriptor::default());
    Ok((texture, view))
}

fn entry(binding: u32, ty: gpu::BindingType) -> gpu::BindGroupLayoutEntry {
    gpu::BindGroupLayoutEntry {
        binding,
        ty,
        visibility: gpu::ShaderStages::FRAGMENT,
        count: None,
    }
}

fn image_layout(
    device: &gpu::Device,
    sampler: Option<gpu::SamplerBindingType>,
) -> gpu::BindGroupLayout {
    let mut entries = vec![entry(
        0,
        gpu::BindingType::Texture {
            sample_type: gpu::TextureSampleType::Float {
                filterable: sampler == Some(gpu::SamplerBindingType::Filtering),
            },
            view_dimension: gpu::TextureViewDimension::D2,
            multisampled: false,
        },
    )];
    if let Some(sampler) = sampler {
        entries.push(entry(1, gpu::BindingType::Sampler(sampler)));
    }
    device.create_bind_group_layout(&gpu::BindGroupLayoutDescriptor {
        label: Some("UI blur input"),
        entries: &entries,
    })
}

fn image_group(
    device: &gpu::Device,
    layout: &gpu::BindGroupLayout,
    view: &gpu::TextureView,
    sampler: Option<&gpu::Sampler>,
) -> gpu::BindGroup {
    let mut entries = vec![gpu::BindGroupEntry {
        binding: 0,
        resource: gpu::BindingResource::TextureView(view),
    }];
    if let Some(sampler) = sampler {
        entries.push(gpu::BindGroupEntry {
            binding: 1,
            resource: gpu::BindingResource::Sampler(sampler),
        });
    }
    device.create_bind_group(&gpu::BindGroupDescriptor {
        label: Some("UI blur input"),
        layout,
        entries: &entries,
    })
}

fn fullscreen_pipeline(
    device: &gpu::Device,
    module: &gpu::ShaderModule,
    fragment: &str,
    layouts: &[Option<&gpu::BindGroupLayout>],
    format: gpu::TextureFormat,
) -> gpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&gpu::PipelineLayoutDescriptor {
        label: Some(fragment),
        bind_group_layouts: layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
        label: Some(fragment),
        layout: Some(&layout),
        vertex: gpu::VertexState {
            module,
            entry_point: Some("fullscreen"),
            buffers: &[],
            compilation_options: gpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(gpu::FragmentState {
            module,
            entry_point: Some(fragment),
            compilation_options: gpu::PipelineCompilationOptions::default(),
            targets: &[Some(gpu::ColorTargetState {
                format,
                blend: None,
                write_mask: gpu::ColorWrites::ALL,
            })],
        }),
        primitive: gpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: gpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn fullscreen(
    encoder: &mut gpu::CommandEncoder,
    label: &str,
    output: &gpu::TextureView,
    pipeline: &gpu::RenderPipeline,
    groups: &[&gpu::BindGroup],
) {
    #[cfg(test)]
    if label == FILTER_PASS_LABEL {
        super::pass_counts::filter();
    }
    let attachment = gpu::RenderPassColorAttachment {
        view: output,
        resolve_target: None,
        depth_slice: None,
        ops: gpu::Operations {
            load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT),
            store: gpu::StoreOp::Store,
        },
    };
    #[cfg(test)]
    super::pass_counts::observe_fullscreen_color(&attachment);
    let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(attachment)],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    for (index, group) in groups.iter().enumerate() {
        pass.set_bind_group(
            u32::try_from(index).expect("UI fullscreen group count"),
            *group,
            &[],
        );
    }
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{device::GpuContext, test_support::SceneTestSession};

    #[test]
    fn blurred_frames_reuse_stride_bind_groups_by_exact_radius() {
        let _session = SceneTestSession::acquire();
        let context = GpuContext::shared_for_test().unwrap();
        let device = context.device();
        let material = crate::upload::material_bind_group_layout(device);
        let mut buffer = BackBuffer::new(
            device,
            context.submission().census(),
            [64, 32],
            gpu::TextureFormat::Rgba8Unorm,
            &material,
        )
        .unwrap();
        let blur = UiBlur {
            radius_px: 16.,
            scale: glam::Vec2::ONE,
        };
        let radius = blur.radius_px.to_bits();
        let next_radius = radius + 1;
        let next_blur = UiBlur {
            radius_px: f32::from_bits(next_radius),
            ..blur
        };

        blur_frame(&context, &mut buffer, blur);
        assert_eq!(buffer.strides.len(), 1);
        let first = buffer.strides[&radius].clone();
        assert_ne!(first[0], first[1]);

        blur_frame(&context, &mut buffer, blur);
        assert_eq!(buffer.strides.len(), 1);
        assert_eq!(buffer.strides[&radius], first);

        blur_frame(&context, &mut buffer, next_blur);
        assert_eq!(buffer.strides.len(), 2);
        assert_eq!(buffer.strides[&radius], first);
        let next = &buffer.strides[&next_radius];
        assert_ne!(next[0], next[1]);
        assert!(next.iter().all(|group| !first.contains(group)));
    }

    fn blur_frame(context: &GpuContext, buffer: &mut BackBuffer, filter: UiBlur) {
        buffer.prepare(std::iter::once(filter)).unwrap();
        let mut encoder = context
            .device()
            .create_command_encoder(&gpu::CommandEncoderDescriptor::default());
        buffer.filter(&mut encoder, filter);
        context
            .submission()
            .submit_commands([encoder.finish()])
            .unwrap()
            .index()
            .unwrap();
    }

    #[test]
    fn back_buffer_and_stride_resources_count_while_the_back_buffer_lives() {
        use worldrunner_render_gpu::census::{ResourceClass, texture_bytes};
        let _session = SceneTestSession::acquire();
        let context = GpuContext::shared_for_test().unwrap();
        let census = context.submission().census().clone();
        let before = census.snapshot();
        let material = crate::upload::material_bind_group_layout(context.device());
        let mut buffer = BackBuffer::new(
            context.device(),
            &census,
            [64, 32],
            gpu::TextureFormat::Rgba8Unorm,
            &material,
        )
        .unwrap();
        let blur = UiBlur {
            radius_px: 16.,
            scale: glam::Vec2::ONE,
        };
        buffer.prepare(std::iter::once(blur)).unwrap();
        let snapshot = census.snapshot();
        let display = texture_bytes(buffer.view.texture());
        let reduced = texture_bytes(buffer.reduced[&2].views[0].texture());
        assert_eq!(
            snapshot.get(ResourceClass::RenderTarget) - before.get(ResourceClass::RenderTarget),
            display + 2 * reduced,
            "the display and reduced textures count as render targets"
        );
        assert_eq!(
            snapshot.get(ResourceClass::Uniform) - before.get(ResourceClass::Uniform),
            32,
            "each stride pair counts two 16-byte uniform buffers"
        );
        drop(buffer);
        assert_eq!(census.snapshot(), before);
    }
}
