//! Test-only accessors of this module's types.

use super::*;

impl SceneGpu {
    /// Records the view's objects with render pipelines the caller built, one for each pipeline
    /// index, and a bind group for each material (see
    /// [`PreparedObjects::material_groups`](crate::object::prepared::PreparedObjects::material_groups)).
    /// Only tests draw this way; the scene's passes use
    /// [`draw_objects_prepared`](Self::draw_objects_prepared).
    pub(crate) fn draw_objects(
        &self,
        pass: &mut RenderPass<'_>,
        frame_group: &BindGroup,
        (pipelines, materials): (
            &(impl std::ops::Index<usize, Output = wgpu::RenderPipeline> + ?Sized),
            &[BindGroup],
        ),
        cascade: Option<ShadowCascade>,
    ) -> DrawnObjects {
        let view = self.begin_objects(pass, frame_group, cascade);
        let mut sink = FixedSink::new(pass, pipelines, materials);
        let objects = self.record_selection::<false>(
            &mut sink,
            super::super::compaction::SelectionView {
                cascade,
                frame: &view.frame,
            },
            &view.selection.ranges,
        );
        view.drawn(objects, crate::draw::DrawCount::default())
    }
}

impl<'a, P: ?Sized, I: ?Sized> FixedSink<'a, P, I> {
    pub(in super::super) fn new(
        pass: &'a mut P,
        pipelines: &'a I,
        materials: &'a [BindGroup],
    ) -> Self {
        Self {
            pass,
            pipelines,
            materials,
            state: BoundState::default(),
        }
    }
}

impl<P, I> DrawSink for FixedSink<'_, P, I>
where
    P: PassCommands + ?Sized,
    I: Index<usize, Output = RenderPipeline> + ?Sized,
{
    fn instances(&mut self, current: &Buffer, previous: Option<&Buffer>, _skin: Option<&Buffer>) {
        self.pass.set_vertex_buffer(1, current);
        // Only velocity pipelines declare this buffer; the others ignore the extra binding.
        if let Some(previous) = previous {
            self.pass.set_vertex_buffer(2, previous);
        }
    }

    fn vertices(&mut self, vertices: &Buffer) {
        self.pass.set_vertex_buffer(0, vertices);
    }

    fn indices(&mut self, indices: &Buffer) {
        self.pass
            .set_index_buffer(indices, super::super::mesh_arena::INDEX_FORMAT);
    }

    fn draw(&mut self, draw: Draw) {
        // Every scene pass draws objects through the object programs; only tests record
        // through these fixed pipelines, which have no skinned layout.
        assert!(
            !draw.geometry.is_skinned(),
            "a fixed object route reached skinned geometry"
        );
        let (set_pipeline, set_material) =
            self.state.bind(draw.pipeline, draw.geometry, draw.material);
        if set_pipeline {
            self.pass.set_pipeline(&self.pipelines[draw.pipeline]);
        }
        if set_material {
            self.pass
                .set_bind_group(MATERIAL_GROUP, &self.materials[draw.material], &[]);
        }
        self.pass
            .draw_indexed(draw.indices, draw.base_vertex, draw.instances);
    }
}

/// Records draws with render pipelines the caller built, one for each pipeline index, and a bind
/// group for each material. Only tests use it: the shadow-depth walks in `fade_empty` and
/// `curved_wind` and the foliage tests draw with pipelines they build themselves. No scene pass
/// draws this way.
pub(crate) struct FixedSink<'a, P: ?Sized, I: ?Sized> {
    pub(super) pass: &'a mut P,
    pub(super) pipelines: &'a I,
    pub(super) materials: &'a [BindGroup],
    pub(super) state: BoundState,
}
