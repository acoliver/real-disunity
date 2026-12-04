//! A display-format target and two reduced textures for ordered UI blur.
use std::collections::{BTreeMap, BTreeSet};
use wgpu::{self as gpu, util::DeviceExt};
use worldrunner_world_simulation::ui::presentation::UiBlur;

const FILTER_FORMAT: gpu::TextureFormat = gpu::TextureFormat::Rgba16Float;

pub(super) struct BackBuffer {
    pub(super) view: gpu::TextureView,
    pub(super) composite: gpu::RenderPipeline,
    pub(super) size: [u32; 2],
    pub(super) format: gpu::TextureFormat,
    device: gpu::Device,
    downsample: gpu::RenderPipeline,
    display_source: gpu::BindGroup,
    gaussian: gpu::RenderPipeline,
    linear_layout: gpu::BindGroupLayout,
    stride_layout: gpu::BindGroupLayout,
    sampler: gpu::Sampler,
    reduced: BTreeMap<u32, Reduced>,
    blitter: gpu::util::TextureBlitter,
}

struct Reduced {
    views: [gpu::TextureView; 2],
    sources: [gpu::BindGroup; 2],
}

impl BackBuffer {
    pub(super) fn new(
        device: &gpu::Device,
        size: [u32; 2],
        format: gpu::TextureFormat,
        material: &gpu::BindGroupLayout,
    ) -> Self {
        let view = target(
            device,
            "UI back buffer",
            size,
            format,
            gpu::TextureUsages::COPY_SRC,
        );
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
        let display_layout = image_layout(device, false);
        let linear_layout = image_layout(device, true);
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
        let downsample = filter_pipeline(device, &module, "downsample", &[Some(&display_layout)]);
        let gaussian = filter_pipeline(
            device,
            &module,
            "gaussian",
            &[Some(&linear_layout), Some(&stride_layout)],
        );
        let composite =
            crate::renderer::overlay::build_blur(device, format, size, material, &linear_layout);
        Self {
            view,
            composite,
            size,
            format,
            device: device.clone(),
            downsample,
            display_source,
            gaussian,
            linear_layout,
            stride_layout,
            sampler,
            reduced: BTreeMap::new(),
            blitter: gpu::util::TextureBlitter::new(device, format),
        }
    }

    pub(super) fn prepare_reduced(&mut self, filters: impl Iterator<Item = UiBlur>) {
        let needed: BTreeSet<_> = filters.map(divisor).collect();
        self.reduced.retain(|key, _| needed.contains(key));
        for key in needed {
            self.reduced.entry(key).or_insert_with(|| {
                let size = self.size.map(|d| d.div_ceil(key));
                let views = std::array::from_fn(|_| {
                    target(
                        &self.device,
                        "reduced UI blur",
                        size,
                        FILTER_FORMAT,
                        gpu::TextureUsages::empty(),
                    )
                });
                let sources = views.each_ref().map(|view| {
                    image_group(&self.device, &self.linear_layout, view, Some(&self.sampler))
                });
                Reduced { views, sources }
            });
        }
    }

    pub(super) fn filter(
        &self,
        encoder: &mut gpu::CommandEncoder,
        filter: UiBlur,
    ) -> &gpu::BindGroup {
        let reduced = &self.reduced[&divisor(filter)];
        fullscreen(
            encoder,
            &reduced.views[0],
            &self.downsample,
            &[&self.display_source],
        );
        let size = glam::UVec2::from(self.size).as_vec2();
        let stride = (filter.radius_px / 16.) / size;
        let horizontal = self.stride([stride.x, 0.]);
        let vertical = self.stride([0., stride.y]);
        fullscreen(
            encoder,
            &reduced.views[1],
            &self.gaussian,
            &[&reduced.sources[0], &horizontal],
        );
        fullscreen(
            encoder,
            &reduced.views[0],
            &self.gaussian,
            &[&reduced.sources[1], &vertical],
        );
        &reduced.sources[0]
    }

    fn stride(&self, [x, y]: [f32; 2]) -> gpu::BindGroup {
        let bytes = [x, y, 0., 0.].map(f32::to_le_bytes).concat();
        let buffer = self
            .device
            .create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: Some("UI Gaussian stride"),
                contents: &bytes,
                usage: gpu::BufferUsages::UNIFORM,
            });
        self.device.create_bind_group(&gpu::BindGroupDescriptor {
            label: Some("UI Gaussian stride"),
            layout: &self.stride_layout,
            entries: &[gpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    }

    pub(super) fn present(&self, encoder: &mut gpu::CommandEncoder, output: &gpu::TextureView) {
        // The output contract only promises a render attachment, including for swapchains.
        self.blitter.copy(&self.device, encoder, &self.view, output);
    }
}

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
    label: &str,
    [width, height]: [u32; 2],
    format: gpu::TextureFormat,
    extra: gpu::TextureUsages,
) -> gpu::TextureView {
    device
        .create_texture(&gpu::TextureDescriptor {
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
        })
        .create_view(&gpu::TextureViewDescriptor::default())
}

fn entry(binding: u32, ty: gpu::BindingType) -> gpu::BindGroupLayoutEntry {
    gpu::BindGroupLayoutEntry {
        binding,
        ty,
        visibility: gpu::ShaderStages::FRAGMENT,
        count: None,
    }
}

fn image_layout(device: &gpu::Device, linear: bool) -> gpu::BindGroupLayout {
    let mut entries = vec![entry(
        0,
        gpu::BindingType::Texture {
            sample_type: gpu::TextureSampleType::Float { filterable: linear },
            view_dimension: gpu::TextureViewDimension::D2,
            multisampled: false,
        },
    )];
    if linear {
        entries.push(entry(
            1,
            gpu::BindingType::Sampler(gpu::SamplerBindingType::Filtering),
        ));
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

fn filter_pipeline(
    device: &gpu::Device,
    module: &gpu::ShaderModule,
    fragment: &str,
    layouts: &[Option<&gpu::BindGroupLayout>],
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
                format: FILTER_FORMAT,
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
    output: &gpu::TextureView,
    pipeline: &gpu::RenderPipeline,
    groups: &[&gpu::BindGroup],
) {
    let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
        label: Some("UI back-buffer filter"),
        color_attachments: &[Some(gpu::RenderPassColorAttachment {
            view: output,
            resolve_target: None,
            depth_slice: None,
            ops: gpu::Operations {
                load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT),
                store: gpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(pipeline);
    for (index, group) in groups.iter().enumerate() {
        pass.set_bind_group(
            u32::try_from(index).expect("UI filter group count"),
            *group,
            &[],
        );
    }
    pass.draw(0..3, 0..1);
}
