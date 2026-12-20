//! Storage lent to one mapping pass and returned after the build consumes its input.

use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Weak};

use worldrunner_render_program::ids::{MaterialId, RendererId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::CameraProbe;
use worldrunner_render_program::unity::offscreen::frame::{
    Attachments, DrawList, DrawRaster, ListDraw, Material, OffscreenFrame, Record,
};
use worldrunner_world_simulation::graphics::RendererListDesc;

use super::globals::GlobalCache;
use super::reuse::Cached;
use super::{Available, Placed};

pub(in crate::offscreen) struct FrameStorage {
    frame: Option<OffscreenFrame>,
    placements: Vec<Placed>,
    // Clear would release every B-tree node. Track writes in this pass and remove any unwritten
    // entries before handing the frame to the builder. Previous values never supply a mapping.
    pub(crate) materials_written: FxHashSet<MaterialId>,
    pub(crate) material_sources: FxHashMap<MaterialId, Weak<Material>>,
    pub(super) globals: GlobalCache,
    pub(crate) log_counts: bool,
    cache: DrainCache,
    /// Tests set it to map without the main-light memo.
    #[cfg(test)]
    pub(crate) unmemoized_lights: bool,
    // The previous update's mapping of each renderer, by snapshot index.
    renderer_cache: Vec<Option<Cached>>,
    pub(in crate::offscreen) empty_slots: Arc<Vec<MaterialId>>,
    pub(crate) renderers_written: FxHashSet<RendererId>,
    pub(crate) slots: Vec<Vec<MaterialId>>,
    pub(in crate::offscreen) draws: Vec<Vec<ListDraw>>,
    /// The retained resolutions of the previous pass, one per list position
    /// in the order lists are resolved. A position is the nth `draw_list`
    /// call of the pass, not the list id: ids can be created in any order.
    pub(crate) retained_lists: Vec<Option<RetainedList>>,
    pub(crate) retained_list_position: usize,
    /// The retained cull results of the previous pass, by cull record id.
    pub(crate) retained_culls: FxHashMap<u64, RetainedCull>,
    /// The next revision to hand out, starting at 1. Revisions are counters, not
    /// hashes of content: two different contents never share one.
    pub(crate) next_revision: u64,
}

/// The inputs a retained list resolution was made from, and the list it made.
/// The report counts a resolution produced are stored alongside so a hit
/// re-adds them exactly.
#[derive(Clone)]
pub(crate) struct RetainedList {
    pub(crate) desc: RendererListDesc,
    pub(crate) target: Attachments,
    pub(crate) raster: DrawRaster,
    /// The view layer the resolution drew with.
    pub(crate) values: Arc<PropertyLayer>,
    pub(crate) eye_bits: [u32; 3],
    pub(crate) main: (bool, u32, u32),
    pub(crate) override_material:
        Option<(worldrunner_world_simulation::graphics::MaterialId, u64, u64)>,
    pub(crate) culled: Arc<super::super::script::Culled>,
    pub(crate) cull_mask: u32,
    pub(crate) candidates: Vec<RetainedCandidate>,
    pub(crate) list: Arc<DrawList>,
    pub(crate) counts: RetainedCounts,
}

/// One candidate renderer's inputs as the resolution read them.
#[derive(Clone)]
pub(crate) struct RetainedCandidate {
    pub(crate) index: usize,
    pub(crate) revision: Option<u64>,
    pub(crate) usable: bool,
    /// `(material id, generation, shader revision)` for each slot material
    /// the candidate reads, in slot order.
    pub(crate) materials: Vec<(worldrunner_world_simulation::graphics::MaterialId, u64, u64)>,
}

/// The report counts one resolution produced.
#[derive(Default, Clone)]
pub(crate) struct RetainedCounts {
    pub(crate) left_out: Vec<(String, usize)>,
    pub(crate) draws_by_tag: Vec<(String, usize)>,
    pub(crate) drawn: bool,
    pub(crate) shadow_drawn: bool,
    pub(crate) empty: bool,
    pub(crate) shadow_outside_view: usize,
}

/// A retained cull result and the inputs it was computed from.
#[derive(Clone)]
pub(crate) struct RetainedCull {
    pub(crate) record: usize,
    pub(crate) mask: u32,
    pub(crate) planes: Vec<[f32; 4]>,
    pub(crate) candidates: Vec<(usize, Option<u64>)>,
    pub(crate) culled: Arc<super::super::script::Culled>,
    pub(crate) kept: usize,
    pub(crate) out_by_planes: usize,
}

#[derive(Default)]
enum DrainCache {
    #[default]
    Enabled,
    #[cfg(test)]
    Disabled,
}

impl Default for FrameStorage {
    fn default() -> Self {
        Self {
            frame: None,
            placements: Vec::new(),
            materials_written: FxHashSet::default(),
            material_sources: FxHashMap::default(),
            globals: GlobalCache::default(),
            log_counts: false,
            cache: DrainCache::default(),
            #[cfg(test)]
            unmemoized_lights: false,
            renderer_cache: Vec::new(),
            empty_slots: Arc::default(),
            renderers_written: FxHashSet::default(),
            slots: Vec::new(),
            draws: Vec::new(),
            retained_lists: Vec::new(),
            retained_list_position: 0,
            retained_culls: FxHashMap::default(),
            next_revision: 1,
        }
    }
}

impl FrameStorage {
    pub(in crate::offscreen) fn with_counts(log_counts: bool) -> Self {
        Self {
            log_counts,
            ..Self::default()
        }
    }

    /// Hands out the next revision, unique within this storage.
    pub(crate) fn next_revision(&mut self) -> u64 {
        let revision = self.next_revision;
        self.next_revision = self.next_revision.saturating_add(1).max(1);
        revision
    }

    pub(crate) fn begin(&mut self, available: &Available) -> (OffscreenFrame, Vec<Placed>) {
        self.materials_written.clear();
        self.renderers_written.clear();
        self.retained_list_position = 0;
        if !self.cache_drain() {
            self.retained_lists.clear();
            self.retained_culls.clear();
        }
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
    pub(crate) fn take_renderer_cache(&mut self, count: usize) -> Vec<Option<Cached>> {
        let mut cache = std::mem::take(&mut self.renderer_cache);
        if cache.len() != count || !self.cache_drain() {
            cache.clear();
        }
        if self.cache_drain() {
            cache.resize_with(count, || None);
        }
        cache
    }

    pub(crate) fn keep_renderer_cache(&mut self, cache: Vec<Option<Cached>>) {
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
    pub(crate) fn discard_unwritten(&mut self, frame: &mut OffscreenFrame) {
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
        // Retained lists are shared with the frame's records, so
        // `Arc::into_inner` above left them alone; they stay in
        // `retained_lists` for the next pass. A retained list whose frame
        // record was recycled into `draws` is still held by the retained
        // entry, so nothing is lost either way.
        placements.clear();
        self.placements = placements;
        self.frame = Some(frame);
    }
}
