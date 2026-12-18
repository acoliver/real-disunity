//! What the slot lists of reused renderers stay valid for. A list names materials by the ids the
//! frame gives them: a world material's own id, or for a renderer with a render queue of its own
//! the next free id of the order in which the update first met each (material, queue) pair. A list
//! stays valid while the snapshot's materials and the available shaders are those of the update
//! before and the ids have not been renumbered. Every renumbering and every change of the inputs
//! starts a new epoch, and a list made in another epoch is checked slot by slot as before.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use worldrunner_render_program::ids::MaterialId;
use worldrunner_world_simulation::graphics::{
    MaterialId as WorldMaterialId, ShaderId, SharedSection, WorldMaterial,
};

use super::Available;
use crate::offscreen::ids;

type MaterialsSection = SharedSection<BTreeMap<WorldMaterialId, Arc<WorldMaterial>>>;

/// The world material and render queue a frame material was bound from.
pub(super) type Pair = (WorldMaterialId, Option<i32>);

#[derive(Default)]
pub(in crate::offscreen) struct Kept {
    materials: Option<MaterialsSection>,
    shaders: BTreeSet<ShaderId>,
    queued: BTreeMap<(WorldMaterialId, i32), MaterialId>,
    bindings: FxHashMap<MaterialId, Pair>,
    epoch: u64,
    /// The queued ids this update has met, which are the first `seen` ids.
    seen: usize,
    /// Whether the slot lists made in this epoch are still valid in this update.
    reusable: bool,
    /// The slot lists this update has walked, by address. The renderer cache holds them.
    walked: FxHashSet<usize>,
}

fn variant(id: MaterialId) -> usize {
    ids::queued_variant(id).map_or(usize::MAX, |variant| {
        usize::try_from(variant).unwrap_or(usize::MAX)
    })
}

impl Kept {
    pub(super) fn begin(
        &mut self,
        materials: &MaterialsSection,
        available: &Available,
        cache: bool,
    ) {
        let same = cache
            && self
                .materials
                .as_ref()
                .is_some_and(|held| held.ptr_eq(materials))
            && self.shaders.iter().eq(available.shaders.keys());
        if !same {
            self.queued.clear();
            self.bindings.clear();
            self.epoch += 1;
            self.materials = Some(materials.clone());
            self.shaders = available.shaders.keys().copied().collect();
        }
        self.reusable = same;
        self.seen = 0;
        self.walked.clear();
    }

    pub(super) const fn epoch(&self) -> u64 {
        self.epoch
    }

    /// The ids of the queued materials with the world material each was made for.
    pub(super) fn originals(&self) -> impl Iterator<Item = (MaterialId, WorldMaterialId)> + '_ {
        self.queued.iter().map(|(&(id, _), &named)| (named, id))
    }

    /// The id of `key`. Met in the order of the update before, a pair keeps its id. A pair out of
    /// that order, or a new one before the pairs the update before met later, is numbered as the
    /// first update to meet the pairs in this order would number it.
    pub(super) fn queued_id(&mut self, key: (WorldMaterialId, i32)) -> MaterialId {
        if let Some(&named) = self.queued.get(&key) {
            let at = variant(named);
            if at < self.seen {
                return named;
            }
            if at == self.seen {
                self.seen += 1;
                return named;
            }
        }
        self.renumber_from_seen();
        let named = ids::queued_material(u32::try_from(self.seen).unwrap_or(u32::MAX));
        self.queued.insert(key, named);
        self.seen += 1;
        named
    }

    /// Forgets the ids of the pairs this update has not met. A list that names one is stale.
    fn renumber_from_seen(&mut self) {
        if self.queued.len() <= self.seen {
            return;
        }
        let seen = self.seen;
        self.queued.retain(|_, named| variant(*named) < seen);
        self.bindings.retain(|named, _| variant(*named) < seen);
        self.epoch += 1;
        self.reusable = false;
    }

    pub(super) fn finish(&mut self) {
        self.renumber_from_seen();
    }

    pub(super) fn bound(&mut self, named: MaterialId, pair: Pair) {
        self.bindings.insert(named, pair);
    }

    pub(super) fn pair_of(&self, named: MaterialId) -> Option<Pair> {
        self.bindings.get(&named).copied()
    }

    /// Whether the lists made in `epoch` are valid in this update.
    pub(super) const fn lists_valid(&self, epoch: u64) -> bool {
        self.reusable && self.epoch == epoch
    }

    /// Notes that `list` is walked, and whether it was not already.
    pub(super) fn walk(&mut self, list: &Arc<Vec<MaterialId>>) -> bool {
        self.walked.insert(Arc::as_ptr(list).addr())
    }

    pub(super) fn unwalk(&mut self, list: &Arc<Vec<MaterialId>>) {
        self.walked.remove(&Arc::as_ptr(list).addr());
    }
}
