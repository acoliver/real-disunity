use crate::shader::rewrite::ShaderRewrite;

#[derive(Clone, Copy)]
enum OverlayVariant<'a> {
    Ordinary {
        material: &'a wgpu::BindGroupLayout,
        depth: bool,
    },
    Blur {
        material: &'a wgpu::BindGroupLayout,
        source: &'a wgpu::BindGroupLayout,
    },
    Stream(&'a wgpu::BindGroupLayout),
}

pub(crate) fn build(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    material: &wgpu::BindGroupLayout,
    depth: bool,
) -> wgpu::RenderPipeline {
    build_overlay(
        device,
        format,
        size,
        OverlayVariant::Ordinary { material, depth },
    )
}

pub(crate) fn build_blur(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    material: &wgpu::BindGroupLayout,
    blur: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    build_overlay(
        device,
        format,
        size,
        OverlayVariant::Blur {
            material,
            source: blur,
        },
    )
}

pub(crate) fn build_stream(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    planes: &wgpu::BindGroupLayout,
) -> wgpu::RenderPipeline {
    build_overlay(device, format, size, OverlayVariant::Stream(planes))
}

fn build_overlay(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    variant: OverlayVariant<'_>,
) -> wgpu::RenderPipeline {
    let (material, extra, tested, shader, fragment) = match variant {
        OverlayVariant::Ordinary { material, depth } => {
            (Some(material), None, depth, source(depth), "fs_ui_overlay")
        }
        OverlayVariant::Blur { material, source } => (
            Some(material),
            Some(source),
            false,
            blur_source(),
            "fs_ui_blur",
        ),
        OverlayVariant::Stream(planes) => {
            (None, Some(planes), false, stream_source(), "fs_ui_stream")
        }
    };
    let depth_layout = tested.then(|| depth_layout(device));
    let module = super::scene_shader(device, "native UI overlay", &shader);
    let distance_layout = crate::dynamic::distance::layout(device);
    let groups = overlay_group_order(tested, material.is_some(), extra.is_some())
        .into_iter()
        .map(|group| match group {
            Some(OverlayGroup::Depth) => depth_layout.as_ref(),
            Some(OverlayGroup::Material) => material,
            Some(OverlayGroup::Distance) => Some(&distance_layout),
            Some(OverlayGroup::Extra) => extra,
            None => None,
        })
        .collect::<Vec<_>>();
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("native UI overlay"),
        bind_group_layouts: &groups,
        immediate_size: 0,
    });
    let vertices = crate::geometry::vertex_attributes();
    let instances = crate::geometry::draw_instance_attributes();
    let buffers = super::vertex_buffers(&vertices, &instances);
    let tint = [wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x4,
        offset: 0,
        shader_location: crate::geometry::UNLIT_TINT_LOCATION,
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
    pipeline(device, &module, &layout, &buffers, format, size, fragment)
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
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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

const STREAM_FRAGMENT: &str = "// UI_STREAM_FRAGMENT\n";

fn overlay_parts() -> (&'static str, &'static str) {
    include_str!("../shader/overlay.wgsl")
        .split_once(STREAM_FRAGMENT)
        .expect("overlay shader has a stream-only fragment section")
}

fn blur_source() -> String {
    format!(
        "{}\n{}",
        source(false),
        include_str!("../shader/overlay_blur.wgsl")
    )
}

fn stream_source() -> String {
    format!("{}\n{}", source(false), overlay_parts().1)
}

pub(crate) fn source(depth: bool) -> String {
    let source = overlay_parts()
        .0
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverlayGroup {
    Depth,
    Material,
    Distance,
    Extra,
}

fn overlay_group_order(tested: bool, material: bool, extra: bool) -> Vec<Option<OverlayGroup>> {
    let mut groups = vec![
        None,
        material.then_some(OverlayGroup::Material),
        Some(OverlayGroup::Distance),
    ];
    if tested {
        groups.push(Some(OverlayGroup::Depth));
    }
    if extra {
        groups.push(Some(OverlayGroup::Extra));
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::{OverlayGroup, overlay_group_order};

    #[test]
    fn tested_and_ordinary_overlay_layouts_share_material_and_distance_indices() {
        let tested = overlay_group_order(true, true, false);
        let ordinary = overlay_group_order(false, true, false);

        assert_eq!(tested[1], Some(OverlayGroup::Material));
        assert_eq!(tested[2], Some(OverlayGroup::Distance));
        assert_eq!(ordinary[1], Some(OverlayGroup::Material));
        assert_eq!(ordinary[2], Some(OverlayGroup::Distance));
        assert_eq!(tested[3], Some(OverlayGroup::Depth));
    }
}
