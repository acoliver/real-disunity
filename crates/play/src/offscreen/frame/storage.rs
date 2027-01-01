//! Storage lent to one mapping pass and returned after the build consumes its input.

use std::ops::Range;
use std::sync::{Arc, Weak};
use std::time::Instant;

use rustc_hash::{FxHashMap, FxHashSet};

use worldrunner_render_program::ids::{MaterialId, RendererId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::CameraProbe;
use worldrunner_render_program::unity::offscreen::frame::{
    Attachments, DrawList, DrawRaster, ListDraw, Material, OffscreenFrame, Record,
};
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, RendererListDesc};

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
    // The previous update's mapping of each renderer, with its stable frame id.
    renderer_cache: Vec<Option<Cached>>,
    renderer_cache_ids: Vec<Option<RendererId>>,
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
    pub(crate) retained_lists: Vec<Option<RetainedList>>,
    pub(crate) retained_list_position: usize,
    previous_retained_list_count: usize,
    pub(crate) retained_culls: FxHashMap<u64, RetainedCull>,
    retained_world: Option<u64>,
    pub(crate) current_cull_ids: FxHashSet<u64>,
    previous_cull_ids: FxHashSet<u64>,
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
    /// The mesh box of each candidate of a shadow list; empty for a drawing list, which reads none.
    pub(crate) mesh_bounds: Vec<Option<[u32; 6]>>,
    pub(crate) materials: Vec<RetainedMaterial>,
    pub(crate) list: Arc<DrawList>,
    pub(crate) counts: RetainedCounts,
}

/// The material generation and shader revision a retained list read.
pub(crate) type RetainedMaterial = (worldrunner_world_simulation::graphics::MaterialId, u64, u64);

/// One candidate renderer's inputs as the resolution read them.
#[derive(Clone)]
pub(crate) struct RetainedCandidate {
    pub(crate) index: usize,
    pub(crate) revision: Option<u64>,
    pub(crate) usable: Option<bool>,
    /// The candidate's range in `RetainedList::materials`.
    pub(crate) materials: Range<usize>,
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
    pub(crate) box_changes: Option<u64>,
    pub(crate) mesh_bounds: Vec<Option<[u32; 6]>>,
}

/// What taking the renderer cache did, for the report.
pub(super) struct CacheTake {
    /// At least one held mapping was discarded because its renderer left the table.
    pub(super) dropped: bool,
    /// The entries the cache held and the renderers the snapshot has.
    pub(super) held: usize,
    pub(super) asked: usize,
}

/// Where each id sits in the last update's table.
fn held_positions(ids: &[Option<RendererId>]) -> FxHashMap<RendererId, usize> {
    ids.iter()
        .enumerate()
        .filter_map(|(position, id)| id.map(|id| (id, position)))
        .collect()
}

/// The retained storage counts and time spent releasing stale entries in one pass.
pub(crate) struct RetentionCounts {
    pub(crate) lists: usize,
    pub(crate) candidates: usize,
    pub(crate) culls: usize,
    pub(crate) drop_ns: u128,
}

#[derive(Default)]
enum DrainCache {
    #[default]
    Enabled,
    #[cfg(test)]
    Disabled,
}

impl FrameStorage {
    pub(crate) fn next_revision(&mut self) -> u64 {
        let revision = self.next_revision.max(1);
        self.next_revision = revision.saturating_add(1).max(1);
        revision
    }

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
        self.retained_list_position = 0;
        self.current_cull_ids.clear();
        // Renderer indices and revisions are local to one world. An empty table
        // gives no new identity, so keep the previous pass's reuse window.
        let world = snapshot
            .renderers
            .first()
            .map(|renderer| renderer.component.identity_parts().0)
            .or(self.retained_world);
        if !self.cache_drain() || world != self.retained_world {
            self.retained_world = world;
            self.retained_lists.clear();
            self.retained_culls.clear();
            self.previous_retained_list_count = 0;
            self.previous_cull_ids.clear();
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

    /// Drops retention entries beyond the pass-specific reuse windows.
    pub(super) fn finish_retention(&mut self) -> RetentionCounts {
        let started = crate::update_timing::Profile::enabled().then(Instant::now);
        if self.cache_drain() {
            self.trim_lists();
            self.trim_culls();
        } else {
            self.previous_retained_list_count = 0;
            self.current_cull_ids.clear();
            self.previous_cull_ids.clear();
        }
        let drop_ns = started.map_or(0, |started| started.elapsed().as_nanos());
        RetentionCounts {
            lists: self.retained_lists.iter().flatten().count(),
            candidates: self
                .retained_lists
                .iter()
                .flatten()
                .map(|list| list.candidates.len())
                .sum(),
            culls: self.retained_culls.len(),
            drop_ns,
        }
    }

    fn trim_lists(&mut self) {
        if self.retained_list_position == 0 {
            return;
        }
        let keep = self
            .retained_list_position
            .max(self.previous_retained_list_count);
        self.retained_lists.truncate(keep);
        if self.retained_lists.capacity() >= self.retained_lists.len().saturating_mul(4) {
            self.retained_lists.shrink_to_fit();
        }
        self.previous_retained_list_count = self.retained_list_position;
    }

    fn trim_culls(&mut self) {
        if self.current_cull_ids.is_empty() {
            return;
        }
        self.retained_culls.retain(|id, _| {
            self.current_cull_ids.contains(id) || self.previous_cull_ids.contains(id)
        });
        self.previous_cull_ids.clear();
        self.previous_cull_ids.extend(self.current_cull_ids.drain());
    }

    /// The renderers the last update mapped, now reordered by their stable frame ids.
    pub(super) fn take_renderer_cache(&mut self, count: usize) -> (Vec<Option<Cached>>, CacheTake) {
        let mut old_ids = std::mem::take(&mut self.renderer_cache_ids);
        let mut cache = std::mem::take(&mut self.renderer_cache);
        let held = cache.len();
        // Room for every new index, so that an entry can move past the old end of a table that grew.
        let room = held.max(count);
        cache.resize_with(room, || None);
        old_ids.resize(room, None);
        let mut positions = None;
        for index in 0..count {
            let Some(id) = self.renderer_ids.get(index) else {
                continue;
            };
            if old_ids.get(index).copied().flatten() == Some(id) {
                continue;
            }
            let positions = positions.get_or_insert_with(|| held_positions(&old_ids));
            if let Some(position) = positions.get(&id).copied() {
                let displaced = old_ids.get(index).copied().flatten();
                cache.swap(index, position);
                old_ids.swap(index, position);
                positions.insert(id, index);
                if let Some(displaced) = displaced {
                    positions.insert(displaced, position);
                }
            }
        }
        let mut dropped = cache.iter().skip(count).any(Option::is_some);
        cache.resize_with(count, || None);
        old_ids.resize(count, None);
        for index in 0..count {
            if old_ids.get(index).copied().flatten() != self.renderer_ids.get(index) {
                dropped |= cache[index].take().is_some();
                old_ids[index] = self.renderer_ids.get(index);
            }
        }
        let taken = CacheTake {
            dropped: self.cache_drain() && dropped,
            held,
            asked: count,
        };
        if !self.cache_drain() {
            cache.clear();
            cache.resize_with(count, || None);
        }
        (cache, taken)
    }

    pub(super) fn keep_renderer_cache(&mut self, cache: Vec<Option<Cached>>) {
        self.renderer_cache_ids = (0..cache.len())
            .map(|index| self.renderer_ids.get(index))
            .collect();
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
        frame.clear_split_prefixes();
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

#[cfg(test)]
mod recycle_prefix_tests {
    use std::sync::Arc;

    use worldrunner_render_program::ids::TextureId;
    use worldrunner_render_program::unity::offscreen::frame::{
        Attachment, Attachments, DrawList, DrawRaster, GlobalState, OffscreenFrame, Record,
    };

    use super::{FrameStorage, Placed};

    #[test]
    fn recycle_releases_split_prefix_before_reclaiming_draw_lists() {
        fn assert_send<T: Send>() {}
        fn assert_sync<T: Sync>() {}
        assert_send::<OffscreenFrame>();
        assert_sync::<OffscreenFrame>();
        let list = Arc::new(DrawList {
            camera_ui: None,
            target: Attachments::single(
                Some(Attachment {
                    texture: TextureId(1),
                    mip: 0,
                }),
                None,
            ),
            raster: DrawRaster::default(),
            values: Arc::default(),
            front_face: wgpu::FrontFace::Ccw,
            draws: Vec::new(),
        });
        let frame = OffscreenFrame {
            records: vec![
                Record::Globals(Arc::new(GlobalState::default())),
                Record::Draws(Arc::clone(&list)),
            ],
            ..OffscreenFrame::default()
        };
        let prefix = Arc::new(GlobalState::default());
        let prefix_weak = Arc::downgrade(&prefix);
        frame.register_split_prefixes(vec![(1..2, prefix)]);
        let weak = Arc::downgrade(&list);
        drop(list);
        let mut storage = FrameStorage::default();
        storage.recycle(frame, Vec::<Placed>::new());
        assert_eq!(
            storage.draws.len(),
            1,
            "the split prefix must not keep the DrawList alive"
        );
        assert!(weak.upgrade().is_none(), "recycling releases the DrawList");
        assert!(
            prefix_weak.upgrade().is_none(),
            "recycling releases the split prefix origin"
        );
    }
}
