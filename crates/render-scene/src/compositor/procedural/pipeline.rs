use super::{LABEL, STRIDE};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Signature {
    pub color: wgpu::TextureFormat,
    pub depth: wgpu::TextureFormat,
    pub samples: u32,
}

pub(super) struct Pipelines {
    pub signature: Signature,
    pub hard: wgpu::RenderPipeline,
    pub soft: wgpu::RenderPipeline,
    pub line_hard: wgpu::RenderPipeline,
    pub line_soft: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl Pipelines {
    pub fn new(device: &wgpu::Device, signature: Signature) -> Self {
        let multisampled = signature.samples > 1;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(LABEL),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(super::CAMERA_BYTES),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(LABEL),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(LABEL),
            source: wgpu::ShaderSource::Wgsl(source(multisampled).into()),
        });
        let make = |compare, topology| {
            pipeline(
                device,
                &pipeline_layout,
                &shader,
                signature,
                compare,
                topology,
            )
        };
        Self {
            signature,
            hard: make(
                wgpu::CompareFunction::LessEqual,
                wgpu::PrimitiveTopology::TriangleList,
            ),
            soft: make(
                wgpu::CompareFunction::Always,
                wgpu::PrimitiveTopology::TriangleList,
            ),
            line_hard: make(
                wgpu::CompareFunction::LessEqual,
                wgpu::PrimitiveTopology::LineList,
            ),
            line_soft: make(
                wgpu::CompareFunction::Always,
                wgpu::PrimitiveTopology::LineList,
            ),
            layout,
        }
    }

    pub fn bind(
        &self,
        device: &wgpu::Device,
        camera: &wgpu::Buffer,
        depth: &wgpu::TextureView,
        parameters: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(LABEL),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: parameters.as_entire_binding(),
                },
            ],
        })
    }
}

fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    signature: Signature,
    compare: wgpu::CompareFunction,
    topology: wgpu::PrimitiveTopology,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(LABEL),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: STRIDE as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3,
                    1 => Unorm8x4,
                    2 => Unorm16x2,
                ],
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology,
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: signature.depth,
            depth_write_enabled: Some(false),
            depth_compare: Some(compare),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: signature.samples,
            ..wgpu::MultisampleState::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs"),
            targets: &[Some(wgpu::ColorTargetState {
                format: signature.color,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::COLOR,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn source(multisampled: bool) -> String {
    let (depth_type, index, sample) = if multisampled {
        (
            "texture_depth_multisampled_2d",
            ", @builtin(sample_index) sample: u32",
            "sample",
        )
    } else {
        ("texture_depth_2d", "", "0")
    };
    include_str!("../../shader/world_procedural.wgsl")
        .replace("DEPTH_TYPE", depth_type)
        .replace("SAMPLE_PARAM", index)
        .replace("SAMPLE_ARG", sample)
}

#[test]
fn world_procedural_cpu_validates_both_depth_shader_variants() {
    for multisampled in [false, true] {
        let module = naga::front::wgsl::parse_str(&source(multisampled)).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }
}
