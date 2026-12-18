//! Storage lent to one mapping pass and returned after the build consumes its input.

use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Weak};

use worldrunner_render_program::ids::{MaterialId, RendererId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::CameraProbe;
use worldrunner_render_program::unity::offscreen::frame::{
    ListDraw, Material, OffscreenFrame, Record,
};

use worldrunner_world_simulation::graphics::GraphicsSnapshot;

use super::globals::GlobalCache;
use super::kept::Kept;
use super::renderer_ids::RendererIds;
use super::reuse::Cached;
use super::{Available, Placed};

#[derive(Default)]
pub(in crate::offscreen) struct FrameStorage {
    frame: Option<OffscreenFrame>,
    placements: Vec<Placed>,
    // Clear would release every B-tree node. Track writes in this pass and remove any unwritten
    // entries before handing the frame to the builder. Previous values never supply a mapping.
    pub(super) materials_written: FxHashSet<MaterialId>,
    pub(super) material_sources: FxHashMap<MaterialId, Weak<Material>>,
    pub(super) globals: GlobalCache,
    /// What the slot lists of the renderer cache stay valid for.
    pub(super) kept: Kept,
    pub(super) log_counts: bool,
    cache: DrainCache,
    /// Tests set it to map without the main-light memo.
    #[cfg(test)]
    pub(super) unmemoized_lights: bool,
    // The previous update's mapping of each renderer, by snapshot index.
    renderer_cache: Vec<Option<Cached>>,
    pub(in crate::offscreen) empty_slots: Arc<Vec<MaterialId>>,
    /// What the script mesh draws of the last update made, which the next shares.
    pub(in crate::offscreen) mesh_draws: crate::offscreen::mesh_draw_memory::MeshDrawMemory,
    pub(in crate::offscreen) renderers_written: FxHashSet<RendererId>,
    pub(in crate::offscreen) renderer_ids: RendererIds,
    pub(super) slots: Vec<Vec<MaterialId>>,
    pub(in crate::offscreen) draws: Vec<Vec<ListDraw>>,
    /// The buffer the lists collect their candidates in, empty between lists.
    pub(in crate::offscreen) candidates: Vec<crate::offscreen::lists::Candidate>,
    /// The layers list items carry for each answer of the main light, which every update shares.
    pub(in crate::offscreen) item_layers: [Option<Arc<PropertyLayer>>; 3],
}

/// What taking the renderer cache did, for the report.
pub(super) struct CacheTake {
    /// The entries were dropped because the snapshot's renderer count changed.
    pub(super) dropped: bool,
    /// The entries the cache held and the renderers the snapshot has.
    pub(super) held: usize,
    pub(super) asked: usize,
}

#[derive(Default)]
enum DrainCache {
    #[default]
    Enabled,
    #[cfg(test)]
    Disabled,
}

impl FrameStorage {
    pub(in crate::offscreen) fn with_counts(log_counts: bool) -> Self {
        Self {
            log_counts,
            ..Self::default()
        }
    }

    pub(super) fn begin(
        &mut self,
        snapshot: &GraphicsSnapshot,
        available: &Available,
    ) -> (OffscreenFrame, Vec<Placed>) {
        self.kept
            .begin(&snapshot.materials, available, self.cache_drain());
        self.materials_written.clear();
        self.renderers_written.clear();
        let mut frame = self.frame.take().unwrap_or_default();
        frame.blit_mesh = None;
        frame.blit_values = PropertyLayer::default();
        frame.render_textures.clear();
        frame.cameras.clear();
        frame.later_reads.clear();
        frame.probe = CameraProbe::default();
        frame.taps.clear();
        frame.undeclared_textures = available.undeclared_textures();
        (frame, std::mem::take(&mut self.placements))
    }

    pub(in crate::offscreen) const fn cache_drain(&self) -> bool {
        matches!(self.cache, DrainCache::Enabled)
    }

    /// The renderers the last update mapped, one entry for each of the `count` renderers of the
    /// snapshot. The entries are dropped when the count differs from the last update's or when
    /// caching is off, and the cache is then empty.
    pub(super) fn take_renderer_cache(&mut self, count: usize) -> (Vec<Option<Cached>>, CacheTake) {
        let mut cache = std::mem::take(&mut self.renderer_cache);
        let held = cache.len();
        let changed = held != count;
        if changed || !self.cache_drain() {
            cache.clear();
        }
        if self.cache_drain() {
            cache.resize_with(count, || None);
        }
        let taken = CacheTake {
            // An empty cache has nothing to drop, as on the first update.
            dropped: self.cache_drain() && changed && held > 0,
            held,
            asked: count,
        };
        (cache, taken)
    }

    pub(super) fn keep_renderer_cache(&mut self, cache: Vec<Option<Cached>>) {
        self.renderer_cache = cache;
    }

    #[cfg(test)]
    pub(in crate::offscreen) fn uncached() -> Self {
        Self {
            cache: DrainCache::Disabled,
            ..Self::default()
        }
    }

    /// Tests only: maps every draw's main light from scratch.
    #[cfg(test)]
    pub(in crate::offscreen) fn unmemoized_lights() -> Self {
        Self {
            unmemoized_lights: true,
            ..Self::default()
        }
    }

    /// Drops what this pass did not write. A map the pass wrote in full has nothing to drop, and
    /// the check spares hashing every id.
    pub(super) fn discard_unwritten(&mut self, frame: &mut OffscreenFrame) {
        let materials = &self.materials_written;
        if materials.len() != self.material_sources.len() {
            self.material_sources.retain(|id, _| materials.contains(id));
        }
        if materials.len() != frame.materials.len() {
            frame.materials.retain(|id, _| materials.contains(id));
        }
        let renderers = &self.renderers_written;
        if renderers.len() != frame.renderers.len() {
            frame.renderers.retain(|id, _| renderers.contains(id));
        }
    }

    pub(in crate::offscreen) fn recycle(
        &mut self,
        mut frame: OffscreenFrame,
        mut placements: Vec<Placed>,
    ) {
        for renderer in frame.renderers.values_mut().rev() {
            // A mapping the renderer cache still holds stays in the frame, so that the next
            // update that reuses it finds its entry in place.
            if Arc::strong_count(&renderer.materials) > 1 {
                continue;
            }
            let slots = std::mem::replace(&mut renderer.materials, Arc::clone(&self.empty_slots));
            if let Some(mut slots) = Arc::into_inner(slots)
                && slots.capacity() > 0
            {
                slots.clear();
                self.slots.push(slots);
            }
        }
        for record in frame.records.drain(..).rev() {
            if let Record::Draws(list) = record
                && let Some(list) = Arc::into_inner(list)
            {
                let mut draws = list.draws;
                draws.clear();
                self.draws.push(draws);
            }
        }
        placements.clear();
        self.placements = placements;
        self.frame = Some(frame);
    }
}
