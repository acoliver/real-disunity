//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

pub(crate) fn depth_pipelines(
    device: &wgpu::Device,
    pipelines: &ScenePipelines,
    settings: DirectionalShadowSettings,
    sampling: worldrunner_render_plan::SceneShadowSampling,
) -> [wgpu::RenderPipeline; crate::pipeline::PipelineKey::ALL.len()] {
    let configuration = caster_configuration(settings, sampling);
    let module = depth_shader(device);
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("shadow caster"),
        bind_group_layouts: &[
            Some(pipelines.frame_layout()),
            Some(pipelines.material_layout()),
        ],
        immediate_size: 0,
    });
    let vertices = vertex_attributes();
    let instances = draw_instance_attributes();
    let buffers = crate::renderer::vertex_buffers(&vertices, &instances);
    // Relief is deliberately flat in directional maps, so its pipelines are identical.
    let objects: [_; 8] = std::array::from_fn(|index| {
        let key = PipelineKey::ALL[(index / 4) * 16 + index % 4];
        object_depth_pipeline(device, key, &layout, &module, &buffers, configuration)
    });
    std::array::from_fn(|index| {
        let key = PipelineKey::ALL[index];
        objects[usize::from(key.sampling.is_impostor()) * 4 + index % 4].clone()
    })
}

pub(crate) fn object_depth_pipeline(
    device: &wgpu::Device,
    key: PipelineKey,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    configuration: worldrunner_render_shadow::DirectionalShadowConfig,
) -> wgpu::RenderPipeline {
    worldrunner_render_shadow::create_depth_pipeline(
        device,
        DepthPipelineDescriptor {
            label: Some("environment"),
            layout,
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("vs_shadow"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers,
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: key.cull_mode(),
                ..Default::default()
            },
            compare: configuration.caster_compare,
            bias: configuration.caster_bias,
            fragment: Some(DepthFragmentState {
                module,
                entry_point: Some(if key.masked {
                    "fs_depth_masked"
                } else {
                    "fs_depth_opaque"
                }),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &key.fragment_constants(1),
                    ..Default::default()
                },
            }),
        },
    )
}

pub(crate) fn depth_shader(device: &wgpu::Device) -> wgpu::ShaderModule {
    let source = depth_source();
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("shadow caster"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

pub(crate) fn uniform_bytes(
    cascades: &super::super::cascades::CascadeViews,
    settings: DirectionalShadowSettings,
) -> Vec<u8> {
    uniform_bytes_with_sampling(
        cascades,
        settings,
        worldrunner_render_plan::SceneShadowSampling::default(),
    )
}
