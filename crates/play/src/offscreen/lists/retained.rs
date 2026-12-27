//! Lists kept across updates: a renderer list whose inputs are unchanged returns the records
//! it made last time instead of being culled, sorted and built again.

use super::super::report::RetainedMiss;
use super::{
    Arc, Attachments, Culled, DrawList, DrawRaster, IMAGE_FRONT_FACE, ListDraw, MainLight, Mapper,
    PropertyLayer, Record, RendererListDesc, Vec3, candidate_indices, census_text, main_key,
};
use crate::offscreen::record_set::RecordSet;

#[derive(Clone, Copy)]
pub(super) struct RetainedInputs<'a> {
    pub(super) position: usize,
    pub(super) desc: &'a RendererListDesc,
    pub(super) culled: &'a Arc<Culled>,
    pub(super) mask: u32,
    pub(super) target: &'a Attachments,
    pub(super) raster: &'a DrawRaster,
    pub(super) values: &'a Arc<PropertyLayer>,
    pub(super) eye: Vec3,
    pub(super) main: &'a MainLight,
}

fn same_draws(held: &[ListDraw], current: &[ListDraw]) -> bool {
    held.len() == current.len()
        && held.iter().zip(current).all(|(held, current)| {
            held.renderer == current.renderer
                && held.slot == current.slot
                && held.material == current.material
                && held.pass == current.pass
                && held.instances == current.instances
                && held.per_draw.same_bits(&current.per_draw)
        })
}

impl Mapper<'_> {
    /// Takes the culling result `id` held from an earlier update when its inputs are unchanged.
    pub(super) fn reuse_cull(
        &mut self,
        (record, id, mask): (usize, u64, u32),
        planes: &[[f32; 4]],
        candidate_inputs: &[(usize, Option<u64>)],
    ) -> bool {
        let Some(held) = self.storage.retained_culls.get(&id) else {
            return false;
        };
        let same_planes = held.planes.len() == planes.len()
            && held.planes.iter().zip(planes).all(|(held, plane)| {
                held.iter()
                    .zip(plane)
                    .all(|(held, current)| held.to_bits() == current.to_bits())
            });
        if held.record != record
            || held.mask != mask
            || !same_planes
            || held.candidates != candidate_inputs
        {
            return false;
        }
        let counter_changed = held.box_changes != self.meshes.box_changes();
        if !planes.is_empty() && !self.cull_bounds_match(held, candidate_inputs) {
            return false;
        }
        self.storage.current_cull_ids.insert(id);
        let report = &mut self.report.lists;
        report.culls += 1;
        report.kept += held.kept;
        report.out_by_planes += held.out_by_planes;
        self.script.culls.insert(id, Arc::clone(&held.culled));
        self.script.cull_masks.insert(id, mask);
        if counter_changed {
            // Retiring a generated mesh identity also changes the bounds counter.
            self.storage
                .retained_culls
                .get_mut(&id)
                .unwrap()
                .box_changes = self.meshes.box_changes();
        }
        true
    }

    fn cull_bounds_match(
        &self,
        held: &super::super::frame::storage::RetainedCull,
        candidates: &[(usize, Option<u64>)],
    ) -> bool {
        if held.box_changes.is_some() && held.box_changes == self.meshes.box_changes() {
            return true;
        }
        held.mesh_bounds.len() == candidates.len()
            && held
                .mesh_bounds
                .iter()
                .zip(candidates)
                .all(|(bounds, (index, _))| self.renderer_bounds_bits(*index) == *bounds)
    }

    pub(super) fn retained_hit(&mut self, inputs: &RetainedInputs<'_>) -> Option<RecordSet> {
        let Some(held) = self
            .storage
            .retained_lists
            .get_mut(inputs.position)
            .and_then(Option::take)
        else {
            self.report
                .lists
                .retained_misses
                .add(RetainedMiss::NoHeldList);
            return None;
        };
        let result = self.retained_hit_held(&held, inputs);
        self.storage.retained_lists[inputs.position] = Some(held);
        match result {
            Ok(hit) => {
                self.report.lists.retained_hits += 1;
                Some(hit)
            }
            Err(reason) => {
                self.report.lists.retained_misses.add(reason);
                None
            }
        }
    }

    pub(super) fn retained_context_matches(
        &self,
        held: &super::super::frame::storage::RetainedList,
        inputs: &RetainedInputs<'_>,
    ) -> bool {
        let RetainedInputs {
            desc,
            culled,
            mask,
            target,
            raster,
            values,
            eye,
            main,
            ..
        } = *inputs;
        held.desc == *desc
            && held.target == *target
            && held.raster == *raster
            && held.cull_mask == mask
            && Arc::ptr_eq(&held.culled, culled)
            && held.eye_bits == eye.to_array().map(f32::to_bits)
            && held.main == main_key(main)
            && held.override_material == self.override_material_key(desc)
            && (Arc::ptr_eq(&held.values, values) || held.values.same_bits(values))
    }

    pub(super) fn retained_materials_match(
        &self,
        held: &super::super::frame::storage::RetainedList,
    ) -> bool {
        held.candidates.iter().all(|candidate| {
            self.materials_match(
                candidate.index,
                &held.materials[candidate.materials.clone()],
            )
        })
    }

    pub(super) fn retained_hit_held(
        &mut self,
        held: &super::super::frame::storage::RetainedList,
        inputs: &RetainedInputs<'_>,
    ) -> Result<RecordSet, RetainedMiss> {
        let desc = inputs.desc;
        if !self.retained_context_matches(held, inputs) {
            return Err(RetainedMiss::Context);
        }
        self.candidates_match(held, desc)?;
        if let RendererListDesc::Draw {
            override_material: Some(id),
            ..
        } = desc
            && self.material(*id, None).is_err()
        {
            return Err(RetainedMiss::OverrideMaterial);
        }
        for (key, count) in &held.counts.left_out {
            census_text::count(&mut self.report.lists.left_out, key, *count);
        }
        for (key, count) in &held.counts.draws_by_tag {
            census_text::count(&mut self.report.lists.draws_by_tag, key, *count);
        }
        if held.counts.empty {
            self.report.lists.empty += 1;
            return Ok(RecordSet::None);
        }
        if held.counts.shadow_drawn {
            self.report.lists.shadow_drawn += 1;
        } else if held.counts.drawn {
            self.report.lists.drawn += 1;
        }
        self.report.lists.shadow_outside_view += held.counts.shadow_outside_view;
        Ok(RecordSet::One(Record::Draws(Arc::clone(&held.list))))
    }

    pub(super) fn candidates_match(
        &mut self,
        held: &super::super::frame::storage::RetainedList,
        desc: &RendererListDesc,
    ) -> Result<(), RetainedMiss> {
        let expected_len = match desc {
            RendererListDesc::Draw { .. } => held.culled.kept.len(),
            RendererListDesc::Shadow { .. } => {
                held.culled.kept.len() + held.culled.outside_view.len()
            }
        };
        if expected_len != held.candidates.len() {
            return Err(RetainedMiss::CandidateSet);
        }
        let mut expected = candidate_indices(&held.culled, desc);
        for candidate in &held.candidates {
            let Some(index) = expected.next() else {
                return Err(RetainedMiss::CandidateSet);
            };
            if index != candidate.index {
                return Err(RetainedMiss::CandidateSet);
            }
            if self.snapshot.renderer_revisions.get(index).copied() != candidate.revision {
                return Err(RetainedMiss::CandidateRevision);
            }
            if matches!(desc, RendererListDesc::Shadow { .. })
                && self.renderer_bounds_bits(candidate.index) != candidate.mesh_bounds
            {
                return Err(RetainedMiss::MeshBounds);
            }
            if let Some(expected) = candidate.usable {
                let actual = self.list_renderer(index).is_ok();
                self.record_list_resolution(index, actual);
                if actual != expected {
                    return Err(RetainedMiss::Usability);
                }
            }
            if !self.materials_match(index, &held.materials[candidate.materials.clone()]) {
                return Err(RetainedMiss::Materials);
            }
        }
        if expected.next().is_some() {
            Err(RetainedMiss::CandidateSet)
        } else {
            Ok(())
        }
    }

    pub(super) fn materials_match(
        &self,
        index: usize,
        held_materials: &[(worldrunner_world_simulation::graphics::MaterialId, u64, u64)],
    ) -> bool {
        let view = &self.snapshot.renderers[index];
        let mut held = held_materials.iter();
        for material in view.materials.iter().flatten() {
            let Some((id, generation, shader_revision)) = held.next() else {
                return false;
            };
            let current_generation = self
                .snapshot
                .materials
                .get(material)
                .map_or(0, |held| held.generation);
            let current_shader_revision = self
                .snapshot
                .materials
                .get(material)
                .and_then(|held| self.available.shader_revisions.get(&held.shader).copied())
                .unwrap_or(0);
            if (*id, *generation, *shader_revision)
                != (*material, current_generation, current_shader_revision)
            {
                return false;
            }
        }
        held.next().is_none()
    }

    pub(super) fn retain_list(
        &mut self,
        inputs: &RetainedInputs<'_>,
        counts: super::super::frame::storage::RetainedCounts,
        draws: Vec<ListDraw>,
        reusable: Option<Arc<DrawList>>,
    ) -> Arc<DrawList> {
        let RetainedInputs {
            position,
            desc,
            culled,
            mask,
            target,
            raster,
            values,
            eye,
            main,
        } = *inputs;
        let (candidates, materials) = self.retained_candidates(desc, culled);
        let list = reusable
            .filter(|held| same_draws(&held.draws, &draws))
            .unwrap_or_else(|| {
                Arc::new(DrawList {
                    camera_ui: None,
                    raster: *raster,
                    target: target.clone(),
                    values: Arc::clone(values),
                    front_face: IMAGE_FRONT_FACE,
                    draws,
                })
            });
        if self.storage.cache_drain() {
            if self.storage.retained_lists.len() <= position {
                self.storage
                    .retained_lists
                    .resize_with(position + 1, || None);
            }
            self.storage.retained_lists[position] =
                Some(super::super::frame::storage::RetainedList {
                    desc: desc.clone(),
                    target: target.clone(),
                    raster: *raster,
                    values: Arc::clone(values),
                    eye_bits: eye.to_array().map(f32::to_bits),
                    main: main_key(main),
                    override_material: self.override_material_key(desc),
                    culled: Arc::clone(culled),
                    cull_mask: mask,
                    candidates,
                    materials,
                    list: Arc::clone(&list),
                    counts,
                });
        }
        list
    }

    pub(super) fn renderer_bounds_bits(&self, index: usize) -> Option<[u32; 6]> {
        let view = &self.snapshot.renderers[index];
        self.available
            .mesh_identity(view)
            .and_then(|mesh| self.meshes.bounds_bits(mesh))
    }

    pub(super) fn retained_candidates(
        &self,
        desc: &RendererListDesc,
        culled: &Culled,
    ) -> (
        Vec<super::super::frame::storage::RetainedCandidate>,
        Vec<super::super::frame::storage::RetainedMaterial>,
    ) {
        let mut materials = Vec::new();
        let candidates = candidate_indices(culled, desc)
            .map(|index| {
                let view = &self.snapshot.renderers[index];
                let start = materials.len();
                for id in view.materials.iter().flatten().copied() {
                    let generation = self
                        .snapshot
                        .materials
                        .get(&id)
                        .map_or(0, |held| held.generation);
                    let shader_revision = self
                        .snapshot
                        .materials
                        .get(&id)
                        .and_then(|held| self.available.shader_revisions.get(&held.shader).copied())
                        .unwrap_or(0);
                    materials.push((id, generation, shader_revision));
                }
                super::super::frame::storage::RetainedCandidate {
                    index,
                    revision: self.snapshot.renderer_revisions.get(index).copied(),
                    usable: self.list_resolution.get(index).copied().flatten(),
                    materials: start..materials.len(),
                    mesh_bounds: matches!(desc, RendererListDesc::Shadow { .. })
                        .then(|| self.renderer_bounds_bits(index))
                        .flatten(),
                }
            })
            .collect();
        (candidates, materials)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use worldrunner_render_program::ids::RendererId;
    use worldrunner_render_program::layers::PropertyLayer;
    use worldrunner_render_program::properties::PropertyValue;
    use worldrunner_render_program::unity::offscreen::frame::{Instances, ListDraw};
    use worldrunner_render_program::unity::shader::PassSelector;

    use super::same_draws;

    #[test]
    fn same_draws_detects_signed_zero_in_per_draw_values() {
        let mut positive = PropertyLayer::default();
        positive.values.set("_signed", PropertyValue::Float(0.0));
        let mut negative = PropertyLayer::default();
        negative.values.set("_signed", PropertyValue::Float(-0.0));
        let draw = |per_draw| ListDraw {
            renderer: RendererId(0),
            slot: 0,
            material: None,
            pass: Arc::new(PassSelector::Index(0)),
            instances: Instances::Count(1),
            per_draw: Arc::new(per_draw),
        };
        assert!(!same_draws(&[draw(positive)], &[draw(negative)]));
    }
}
