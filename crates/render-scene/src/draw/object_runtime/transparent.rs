use worldrunner_render_plan::SceneBlendSortKey;
use worldrunner_render_post::FrameError;

use super::{Named, PreparedSink, SceneGpu};
use crate::draw::ObjectRecording;
use crate::draw::pass_statistics::ObjectDraws;
use crate::draw::visibility::SelectedRange;
use crate::frame::FrameUniform;
use crate::renderer::ScenePipelines;

impl SceneGpu {
    /// `Some` if a scene material can draw through a resident object's selected levels.
    pub(crate) fn blend_depth_write(&self) -> Option<bool> {
        let pairs = self.drawn_pairs();
        pairs
            .iter()
            .filter_map(|&(_, material, _)| self.objects.blend(material))
            .map(|blend| blend.depth_write)
            .max()
    }

    /// Whether any current placement can draw with a stock blended material.
    pub fn uses_stock_mesh_alpha(&self) -> bool {
        self.blend_depth_write().is_some()
    }

    /// Whether a proposed placement uses stock mesh alpha at any LOD.
    pub fn instance_uses_stock_mesh_alpha(
        &self,
        object: worldrunner_render_plan::SceneObject,
    ) -> bool {
        let Some(mesh) = self.mesh_selection.get(object.mesh().raw() as usize) else {
            return false;
        };
        self.selection_uses_stock_mesh_alpha(mesh, object.material().raw() as usize)
    }

    pub(in crate::draw) fn selection_uses_stock_mesh_alpha(
        &self,
        mesh: &crate::draw::visibility::MeshSelection,
        base: usize,
    ) -> bool {
        mesh.material_slots.iter().any(|slots| match slots {
            None => self.objects.blend(base).is_some(),
            Some(slots) => slots
                .iter()
                .any(|slot| self.objects.blend(slot.material().raw() as usize).is_some()),
        })
    }

    pub(crate) fn prepare_blends(
        &self,
        pipelines: &ScenePipelines,
        frame: &FrameUniform,
    ) -> Result<(), FrameError> {
        let selected = self.selected_pipelines(pipelines, frame);
        let context = selected.alpha_context();
        for &(index, material, geometry) in self.drawn_pairs().iter() {
            if let Some(blend) = self.objects.blend(material) {
                let variant = context.blend(blend.kind, blend.depth_write);
                self.objects
                    .pipeline(&variant, index, material, geometry)
                    .map_err(|error| FrameError::FeaturePreparation {
                        feature: "blended objects",
                        reason: error.to_string(),
                    })?;
            }
        }
        Ok(())
    }

    pub(crate) fn draw_blends(&self, pass: &mut wgpu::RenderPass<'_>, pipelines: &ScenePipelines) {
        let frame_group = self.drawing_frame_group();
        let view = self.begin_objects(pass, &frame_group, None);
        let selected = self.selected_pipelines(pipelines, &view.frame);
        let mut scratch = self.sink_scratch.borrow_mut();
        let mut sorted = std::mem::take(&mut scratch.blended_ranges);
        self.sort_blends(&view.selection.ranges, &view.frame, &mut sorted);
        let context = selected.alpha_context();
        let mut sink = PreparedSink::new(pass, &self.objects, &context, &mut scratch);
        sink.recorder.transparent = true;
        let mut drawn = ObjectDraws::new(ObjectRecording::Ranged);
        for (_, range) in &sorted {
            self.record_lod_range(&mut sink, range, &mut drawn);
        }
        sink.finish_in_order();
        sorted.clear();
        scratch.blended_ranges = sorted;
    }

    fn range_has_blend(&self, range: &SelectedRange) -> bool {
        let (_, mesh, material) = range.key;
        let selection = &self.mesh_selection[mesh];
        let lod_has_blend = |lod: usize| match &selection.material_slots[lod] {
            Some(slots) => slots
                .iter()
                .any(|slot| self.objects.blend(slot.material().raw() as usize).is_some()),
            None => self.objects.blend(material).is_some(),
        };
        let lod = range.lod;
        lod_has_blend(lod)
            || self.meshes[mesh].lods[lod].transition.is_some() && lod_has_blend(lod - 1)
    }

    pub(crate) fn blended_receiver_depths(
        &self,
        frame: &FrameUniform,
        clip: [f32; 2],
    ) -> Option<[f32; 2]> {
        use crate::draw::visibility::{placement, relief_ray_stretch};

        self.blend_depth_write()?;
        let camera = self.select_objects(None, frame);
        let axis = -frame.view.row(2).truncate();
        let stretch = relief_ray_stretch(frame.selection_view_projection());
        // Reuse the camera selection and its deformation-aware bounds, without a caster filter.
        let mut depth: Option<[f32; 2]> = None;
        for range in camera
            .ranges
            .iter()
            .filter(|range| self.range_has_blend(range))
        {
            let batch = &self.instances.batches[&range.key];
            let bounds = batch.bounds.borrow();
            for slot in range.slots.clone() {
                let (center, half) =
                    placement(bounds.boxes(slot as usize), bounds.reliefs(), stretch).center_half();
                let middle = axis.dot(center - frame.camera_position);
                let radius = axis.abs().dot(half);
                let near = (middle - radius).max(clip[0]);
                let far = (middle + radius).min(clip[1]);
                if near <= far {
                    depth = Some(depth.map_or([near, far], |[lo, hi]| [lo.min(near), hi.max(far)]));
                }
            }
        }
        depth
    }

    fn sort_blends(
        &self,
        ranges: &[SelectedRange],
        frame: &FrameUniform,
        sorted: &mut Vec<(SceneBlendSortKey, SelectedRange)>,
    ) {
        let forward = -frame.view.row(2).truncate();
        for range in ranges {
            let mesh = range.key.1;
            let lod = range.lod;
            if !self.range_has_blend(range) {
                continue;
            }
            let selection = &self.mesh_selection[mesh];
            let batch = &self.instances.batches[&range.key];
            for slot in range.slots.clone() {
                let (object, _) = batch.get(slot as usize);
                let center = selection.world_bounds(object.transform()).center_half().0;
                let key = SceneBlendSortKey::new(
                    center,
                    frame.camera_position,
                    forward,
                    batch.object_id(slot as usize),
                );
                sorted.push((
                    key,
                    SelectedRange {
                        key: range.key,
                        lod,
                        slots: slot..slot + 1,
                    },
                ));
            }
        }
        sorted.sort_unstable_by_key(|&(key, _)| key);
    }
}

impl<P: worldrunner_render_program::runtime::PassCommands + ?Sized> PreparedSink<'_, P> {
    fn finish_in_order(mut self) {
        let names = &self.scratch.names;
        for held in &self.scratch.held {
            self.recorder.pass.named = Named::ALL;
            self.recorder.record(
                held.draw.clone(),
                names.vertex_buffers.get(held.vertices),
                names.index_buffers.get(held.indices),
                &names.instances[held.instances as usize].0,
            );
        }
        self.scratch.clear();
    }
}
