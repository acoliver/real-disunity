use crate::shader::rewrite::ShaderRewrite;

pub(crate) fn build(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    material: &wgpu::BindGroupLayout,
    depth: bool,
) -> wgpu::RenderPipeline {
    build_overlay(device, format, size, material, depth, None)
}

pub(crate) fn build_blur(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    material: &wgpu::BindGroupLayout,
    blur: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    build_overlay(device, format, size, material, false, Some(blur))
}

fn build_overlay(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    material: &wgpu::BindGroupLayout,
    depth: bool,
    blur: Option<&wgpu::BindGroupLayout>,
) -> wgpu::RenderPipeline {
    let depth_layout = depth.then(|| depth_layout(device));
    let source = source(depth);
    let shader = match blur {
        Some(_) => format!("{source}\n{}", include_str!("../shader/overlay_blur.wgsl")),
        None => source,
    };
    let module = super::scene_shader(device, "native UI overlay", &shader);
    let distance_layout = crate::dynamic::distance::layout(device);
    let mut groups = vec![
        depth_layout.as_ref(),
        Some(material),
        Some(&distance_layout),
    ];
    if let Some(blur) = blur {
        groups.push(Some(blur));
    }
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("native UI overlay"),
        bind_group_layouts: &groups,
        immediate_size: 0,
    });
    let vertices = crate::geometry::vertex_attributes();
    let instances = crate::geometry::instance_attributes();
    let buffers = super::vertex_buffers(&vertices, &instances);
    let tint = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 0,
        shader_location: 9,
    }];
    let buffers = super::unlit::alpha_buffers(&buffers, &tint);
    let corners = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 0,
        shader_location: 12,
    }];
    let buffers = [
        buffers[0].clone(),
        buffers[1].clone(),
        buffers[2].clone(),
        Some(wgpu::VertexBufferLayout {
            array_stride: 16,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &corners,
        }),
    ];
    pipeline(
        device,
        &module,
        &layout,
        &buffers,
        format,
        size,
        if blur.is_some() {
            "fs_ui_blur"
        } else {
            "fs_ui_overlay"
        },
    )
}
fn pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    format: wgpu::TextureFormat,
    size: [u32; 2],
    fragment: &str,
) -> wgpu::RenderPipeline {
    let constants = [
        ("UI_WIDTH", f64::from(size[0])),
        ("UI_HEIGHT", f64::from(size[1])),
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("native UI overlay"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(if fragment == "fs_ui_blur" {
                "vs_ui_blur"
            } else {
                "vs_ui_overlay"
            }),
            buffers,
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: &constants,
                ..Default::default()
            },
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: if fragment == "fs_ui_blur" {
                    &constants
                } else {
                    &[]
                },
                ..Default::default()
            },
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn depth_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("annotation scene depth"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
        ],
    })
}

pub(crate) fn source(depth: bool) -> String {
    let source = include_str!("../shader/overlay.wgsl")
        .anchored(
            "renderer::overlay::source",
            1,
            "UI_DEPTH_BINDINGS",
            if depth {
                include_str!("../shader/overlay_depth.wgsl")
            } else {
                ""
            },
        )
        .anchored(
            "renderer::overlay::source",
            1,
            "UI_DEPTH_TEST",
            if depth { "test_ui_depth(input);" } else { "" },
        );
    super::depth::DepthMode::Independent
        .vertex_source(&format!("{}\n{source}", crate::shader::ENVIRONMENT_WGSL))
        .into_owned()
}
