//! Retained camera culling by renderer mesh bounds.

use std::sync::Arc;
use std::time::Instant;

use super::super::frame::Mapper;
use super::super::script::Culled;

impl Mapper<'_> {
    /// Keeps the renderers the culling record at `record` admits: those of its set, which the world
    /// fixed when the script culled on the layers of `mask`, that are not wholly outside one of
    /// `planes`. Renderers dropped by the planes remain available to shadow lists.
    pub(in crate::offscreen) fn cull(
        &mut self,
        record: usize,
        id: u64,
        mask: u32,
        planes: &[[f32; 4]],
    ) {
        let started = crate::update_timing::Profile::enabled().then(Instant::now);
        self.cull_inner(record, id, mask, planes);
        if let Some(started) = started {
            self.report.adapt_cull_ns += started.elapsed().as_nanos();
            self.report.adapt_cull_calls += 1;
        }
    }

    fn cull_inner(&mut self, record: usize, id: u64, mask: u32, planes: &[[f32; 4]]) {
        let snapshot = self.snapshot;
        let candidates = snapshot.record_renderers(record).unwrap_or_default();
        let candidate_inputs: Vec<(usize, Option<u64>)> = candidates
            .iter()
            .map(|&index| {
                let index = index as usize;
                (index, snapshot.renderer_revisions.get(index).copied())
            })
            .collect();
        if self.reuse_cull((record, id, mask), planes, &candidate_inputs) {
            return;
        }
        let mesh_bounds = self.cull_mesh_bounds(candidates, planes);
        let (mut by_planes, mut culled) = (0, Culled::default());
        for &index in candidates {
            let index = index as usize;
            let view = &snapshot.renderers[index];
            if !planes.is_empty() && {
                let (corners, held) = self.corners_of(view);
                super::super::bounds::outside_planes(planes, &corners[..held])
            } {
                by_planes += 1;
                culled.outside_view.push(index);
            } else {
                culled.kept.push(index);
            }
        }
        let kept = culled.kept.len();
        let culled = self
            .storage
            .retained_culls
            .get(&id)
            .filter(|held| {
                held.culled.kept == culled.kept && held.culled.outside_view == culled.outside_view
            })
            .map_or_else(|| Arc::new(culled), |held| Arc::clone(&held.culled));
        let report = &mut self.report.lists;
        report.culls += 1;
        report.kept += kept;
        report.out_by_planes += by_planes;
        self.storage.current_cull_ids.insert(id);
        self.storage.retained_culls.insert(
            id,
            super::super::frame::storage::RetainedCull {
                record,
                mask,
                planes: planes.to_vec(),
                candidates: candidate_inputs,
                culled,
                kept,
                out_by_planes: by_planes,
                box_changes: self.meshes.box_changes(),
                mesh_bounds,
            },
        );
        let culled = Arc::clone(&self.storage.retained_culls[&id].culled);
        self.script.culls.insert(id, culled);
        self.script.cull_masks.insert(id, mask);
    }

    fn cull_mesh_bounds(&self, candidates: &[u32], planes: &[[f32; 4]]) -> Vec<Option<[u32; 6]>> {
        if planes.is_empty() {
            return Vec::new();
        }
        candidates
            .iter()
            .map(|&index| self.renderer_bounds_bits(index as usize))
            .collect()
    }
}
