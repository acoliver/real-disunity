use super::output::MetadataOutput;
use crate::renderer::ScenePipelines;
use crate::shader::ForwardSourceSet;
#[cfg(test)]
use crate::shader::ForwardSources;
use crate::shader::rewrite::ShaderRewrite;

fn camera_group(
    device: &wgpu::Device,
    uniform: &wgpu::Buffer,
) -> (wgpu::BindGroupLayout, wgpu::BindGroup) {
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("reflection prepass camera"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("reflection prepass camera"),
        layout: &layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        }],
    });
    (layout, group)
}

pub(crate) fn pipelines(
    device: &wgpu::Device,
    uniform: &wgpu::Buffer,
    output: MetadataOutput,
) -> (ScenePipelines, wgpu::BindGroup) {
    let sources = sources(output);
    pipelines_from_inputs(
        device,
        uniform,
        crate::object::contexts::ObjectContextInputs::Prepass(output),
        &sources.terrain,
    )
}

pub(super) fn pipelines_from_inputs(
    device: &wgpu::Device,
    uniform: &wgpu::Buffer,
    object: crate::object::contexts::ObjectContextInputs,
    terrain: &str,
) -> (ScenePipelines, wgpu::BindGroup) {
    let (layout, group) = camera_group(device, uniform);
    (
        ScenePipelines::from_inputs(
            device,
            crate::renderer::SceneTarget {
                format: wgpu::TextureFormat::Rgba16Float,
                samples: 1,
            },
            object,
            terrain,
            None,
            Some(&layout),
        ),
        group,
    )
}

pub(crate) fn sources(output: MetadataOutput) -> ForwardSourceSet {
    let camera = include_str!("../ssao/camera.wgsl");
    let object_source = crate::shader::ENVIRONMENT_WGSL
        .anchored(
            "scene_metadata::geometry::sources",
            1,
            "fn fs_relief_opaque(",
            "fn unused_relief_opaque(",
        )
        .anchored(
            "scene_metadata::geometry::sources",
            1,
            "fn fs_relief_masked(",
            "fn unused_relief_masked(",
        )
        .anchored(
            "scene_metadata::geometry::sources",
            1,
            "fn fs_opaque(",
            "fn unused_opaque(",
        )
        .anchored(
            "scene_metadata::geometry::sources",
            1,
            "fn fs_masked(",
            "fn unused_masked(",
        );
    let object = format!("{object_source}\n{camera}\n{}", output.object_fragment());
    let terrain = format!(
        "{}\n{camera}",
        output.terrain_source(crate::shader::TERRAIN_WGSL)
    );
    ForwardSourceSet { object, terrain }
}

#[cfg(test)]
pub(crate) fn pipelines_from_sources(
    device: &wgpu::Device,
    uniform: &wgpu::Buffer,
    sources: ForwardSources<'_>,
) -> (ScenePipelines, wgpu::BindGroup) {
    let (layout, group) = camera_group(device, uniform);
    (
        ScenePipelines::with_screen_space(
            device,
            crate::renderer::SceneTarget {
                format: wgpu::TextureFormat::Rgba16Float,
                samples: 1,
            },
            sources.object,
            sources.terrain,
            None,
            Some(&layout),
        ),
        group,
    )
}
