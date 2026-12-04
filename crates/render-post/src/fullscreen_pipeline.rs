use wgpu::{
    ColorTargetState, Device, PipelineCompilationOptions, RenderPipeline, RenderPipelineDescriptor,
    ShaderModule, VertexState,
};

/// A post stage's fullscreen-triangle pipeline: the module's `vertex` entry with no vertex
/// buffers, `fragment` with `constants` into `targets`, default primitive and multisample
/// state, no depth, and the layout derived from the shaders.
pub(crate) fn build(
    device: &Device,
    module: &ShaderModule,
    label: &str,
    fragment: &str,
    constants: &[(&str, f64)],
    targets: &[Option<ColorTargetState>],
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: VertexState {
            module,
            entry_point: Some("vertex"),
            compilation_options: PipelineCompilationOptions::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fragment),
            compilation_options: PipelineCompilationOptions {
                constants,
                ..Default::default()
            },
            targets,
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}
