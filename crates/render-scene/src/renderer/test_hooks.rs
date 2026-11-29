//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

/// The sample count, winding and depth mode one object pipeline is built for.
#[derive(Clone, Copy)]
pub(crate) struct ObjectTarget {
    pub(crate) samples: u32,
    pub(crate) front_face: FrontFace,
    pub(crate) depth: DepthMode,
}

#[derive(Clone, Copy)]
pub(crate) struct ObjectState {
    pub(super) key: PipelineKey,
    pub(super) samples: u32,
    pub(super) front_face: FrontFace,
    pub(super) depth_write: bool,
    pub(super) vertex_entry: &'static str,
    pub(super) depth: DepthMode,
}

pub(crate) fn build_variant(
    device: &Device,
    layout: &PipelineLayout,
    buffers: &[Option<VertexBufferLayout<'_>>],
    fragment: FragmentState<'_>,
    state: ObjectState,
) -> RenderPipeline {
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("environment"),
        layout: Some(layout),
        vertex: VertexState {
            module: fragment.module,
            entry_point: Some(state.vertex_entry),
            compilation_options: PipelineCompilationOptions::default(),
            buffers,
        },
        primitive: PrimitiveState {
            topology: PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: state.front_face,
            cull_mode: state.key.cull_mode(),
            unclipped_depth: false,
            polygon_mode: PolygonMode::Fill,
            conservative: false,
        },
        depth_stencil: Some(state.depth.state(state.depth_write)),
        multisample: MultisampleState {
            count: state.samples,
            alpha_to_coverage_enabled: state.key.alpha_to_coverage(state.samples),
            ..Default::default()
        },
        fragment: Some(fragment),
        multiview_mask: None,
        cache: None,
    })
}

/// Builds the one pipeline a single material state requires.
///
/// Only `cull_mode` and the fragment entry point vary with the key. Everything
/// else is shared deliberately: a variant that quietly differed in depth
/// comparison or colour write mask would shade correctly and composite wrongly,
/// which is far harder to see than a shader that fails to compile.
pub(crate) fn build(
    device: &Device,
    key: PipelineKey,
    layout: &PipelineLayout,
    buffers: &[Option<VertexBufferLayout<'_>>],
    target: ObjectTarget,
    fragment: FragmentState<'_>,
) -> RenderPipeline {
    build_variant(
        device,
        layout,
        buffers,
        fragment,
        ObjectState {
            key,
            samples: target.samples,
            front_face: target.front_face,
            depth_write: true,
            depth: target.depth,
            vertex_entry: shader::VERTEX_ENTRY_POINT,
        },
    )
}
