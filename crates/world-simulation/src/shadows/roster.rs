use glam::Vec3;
use rustc_hash::{FxHashMap, FxHashSet};

use super::ShadowCaster;
use super::gather::{CasterSource, Shape, ShapeKey};
use crate::presentation_revisions::PresentationKind;
use crate::{ObjectHandle, World};

#[derive(Clone, Copy)]
struct CachedBounds {
    shape: ShapeKey,
    bounds: Option<(Vec3, Vec3)>,
}

#[derive(Clone)]
struct Slot {
    id: u64,
    source: CasterSource,
    bounds: Option<CachedBounds>,
    mesh: Option<u64>,
}

impl Slot {
    fn current_bounds(
        &mut self,
        world: &World,
        owner: ObjectHandle,
        shape: Shape<'_>,
    ) -> Option<(Vec3, Vec3)> {
        let key = shape.key();
        if let Some(cached) = self.bounds.filter(|cached| cached.shape == key) {
            return cached.bounds;
        }
        let bounds = shape.world_box(world, owner);
        self.bounds = Some(CachedBounds { shape: key, bounds });
        bounds
    }
}

/// One ordered shadow roster per world. The dirty sets receive committed events directly:
/// overflowing the shared presentation ledger cannot invalidate unrelated caster bounds.
#[derive(Clone, Default)]
pub(crate) struct ShadowRoster {
    slots: Vec<Slot>,
    owners: FxHashMap<ObjectHandle, Vec<usize>>,
    meshes: FxHashMap<u64, FxHashSet<usize>>,
    /// Each slot's caster with the slot's id, in roster order. The full output walks this
    /// contiguously instead of a tree of indices plus each slot.
    casters: Vec<Option<(u64, ShadowCaster)>>,
    roots: FxHashSet<ObjectHandle>,
    /// Every caster owner and its ancestors. A changed object outside this set has no caster in
    /// its subtree. Reparenting can add ancestors; [`Self::sync`] adds them, and the set may keep
    /// objects that no longer lead to a caster.
    ancestry: FxHashSet<ObjectHandle>,
    dirty: FxHashMap<usize, bool>,
    needs_index: bool,
    needs_output: bool,
}

impl ShadowRoster {
    pub(crate) fn note_object(
        &mut self,
        owner: ObjectHandle,
        kind: PresentationKind,
        deleted: bool,
    ) {
        if self.slots.is_empty() {
            return;
        }
        match kind {
            PresentationKind::Render => self.mark_owner(owner, false),
            PresentationKind::Hierarchy if deleted => self.mark_owner(owner, true),
            PresentationKind::Hierarchy
            | PresentationKind::Activity
            | PresentationKind::Transform => {
                self.roots.insert(owner);
            }
            _ => {}
        }
    }

    fn mark_owner(&mut self, owner: ObjectHandle, pose: bool) {
        if let Some(slots) = self.owners.get(&owner) {
            for &index in slots {
                mark(&mut self.dirty, index, pose);
            }
        }
    }

    pub(crate) fn note_mesh(&mut self, mesh: u64) {
        if let Some(slots) = self.meshes.get(&mesh) {
            for &index in slots {
                mark(&mut self.dirty, index, false);
            }
        }
    }

    fn replace(&mut self, sources: impl Iterator<Item = (u64, CasterSource)>) {
        let sources: Vec<_> = sources.collect();
        if self
            .slots
            .iter()
            .map(|slot| (slot.id, slot.source))
            .eq(sources.iter().copied())
        {
            return;
        }
        let previous: FxHashMap<_, _> = self
            .slots
            .drain(..)
            .filter_map(|slot| Some((slot.source.renderer, slot.bounds?)))
            .collect();
        self.slots = sources
            .into_iter()
            .map(|(id, source)| Slot {
                id,
                source,
                bounds: previous.get(&source.renderer).copied(),
                mesh: None,
            })
            .collect();
        self.needs_index = true;
    }

    fn index(&mut self, world: &World) {
        self.owners.clear();
        self.ancestry.clear();
        self.meshes.clear();
        self.casters.clear();
        self.casters.resize(self.slots.len(), None);
        self.dirty.clear();
        for (index, slot) in self.slots.iter().enumerate() {
            if let Ok(component) = world.component(slot.source.renderer) {
                self.owners.entry(component.object).or_default().push(index);
                add_chain(&mut self.ancestry, world, component.object);
                mark(&mut self.dirty, index, false);
            }
        }
        self.needs_index = false;
        self.needs_output = true;
    }

    fn sync(&mut self, world: &World) {
        if self.needs_index {
            self.index(world);
        }
        if !self.roots.is_empty() {
            let ancestry = &self.ancestry;
            let roots: Vec<_> = self
                .roots
                .drain()
                .filter(|root| ancestry.contains(root))
                .collect();
            // A changed root may have been reparented under objects not yet in the set.
            for &root in &roots {
                add_chain(&mut self.ancestry, world, root);
            }
            #[cfg(test)]
            super::gather::ROOT_WALKS.with(|count| count.set(count.get() + roots.len()));
            for owner in world.descendants(&roots).into_iter().chain(roots) {
                self.mark_owner(owner, true);
            }
        }
        let mut dirty = std::mem::take(&mut self.dirty);
        for (index, pose) in dirty.drain() {
            self.refresh(world, index, pose);
        }
        self.dirty = dirty;
    }

    fn refresh(&mut self, world: &World, index: usize, pose: bool) {
        #[cfg(test)]
        super::gather::CASTER_WALKS.with(|count| count.set(count.get() + 1));
        let slot = &mut self.slots[index];
        let id = slot.id;
        if pose {
            slot.bounds = None;
        }
        let mesh = world.selected_shadow_mesh(slot.source);
        if mesh != slot.mesh {
            if let Some(old) = slot.mesh {
                unlink_mesh(&mut self.meshes, old, index);
            }
            if let Some(mesh) = mesh {
                self.meshes.entry(mesh).or_default().insert(index);
            }
            slot.mesh = mesh;
        }
        let caster = world.shadow_caster(slot.source, |owner, shape| {
            slot.current_bounds(world, owner, shape)
        });
        let old = std::mem::replace(&mut self.casters[index], caster.map(|caster| (id, caster)));
        self.needs_output |= match (old, caster) {
            (Some((_, old)), Some(caster)) => !same_caster(old, caster),
            (None, None) => false,
            _ => true,
        };
    }
}

fn unlink_mesh(meshes: &mut FxHashMap<u64, FxHashSet<usize>>, mesh: u64, index: usize) {
    if let std::collections::hash_map::Entry::Occupied(mut entry) = meshes.entry(mesh) {
        entry.get_mut().remove(&index);
        if entry.get().is_empty() {
            entry.remove();
        }
    }
}

/// Adds `object` and its ancestors, stopping at the first one already present: the set holds
/// every ancestor of each member.
fn add_chain(ancestry: &mut FxHashSet<ObjectHandle>, world: &World, object: ObjectHandle) {
    let mut node = world.parent(object).ok().flatten();
    ancestry.insert(object);
    while let Some(object) = node {
        if !ancestry.insert(object) {
            break;
        }
        node = world.parent(object).ok().flatten();
    }
}

fn mark(dirty: &mut FxHashMap<usize, bool>, index: usize, pose: bool) {
    *dirty.entry(index).or_default() |= pose;
}

fn same_caster(a: ShadowCaster, b: ShadowCaster) -> bool {
    let bits = |value: Vec3| value.to_array().map(f32::to_bits);
    a.layer == b.layer
        && a.casting_mode == b.casting_mode
        && bits(a.min) == bits(b.min)
        && bits(a.max) == bits(b.max)
}

impl World {
    /// Replace the ordered sources when supplied; otherwise refresh the retained roster. Pass
    /// `None` to reuse the last output. An unchanged roster returns `false` without visiting it.
    /// A visitor returning `false` for any record leaves the output pending for the next call.
    pub fn visit_shadow_casters(
        &mut self,
        sources: Option<impl Iterator<Item = (u64, CasterSource)>>,
        mut visit: impl FnMut(u64, ShadowCaster) -> bool,
    ) -> bool {
        let mut roster = std::mem::take(&mut self.shadow_roster);
        let replace = sources.is_some();
        if let Some(sources) = sources {
            roster.replace(sources);
        }
        let emitted = if self.staging.is_some() {
            // Uncommitted mutations are not in the dirty sets. Do not publish staged bounds.
            for slot in &roster.slots {
                if let Some(caster) = self.gather_shadow_caster(slot.source) {
                    visit(slot.id, caster);
                }
            }
            roster.needs_output = true;
            true
        } else {
            roster.sync(self);
            let emit = replace || std::mem::take(&mut roster.needs_output);
            if emit {
                roster.needs_output = false;
                for &(id, caster) in roster.casters.iter().flatten() {
                    roster.needs_output |= !visit(id, caster);
                }
            }
            emit
        };
        self.shadow_roster = roster;
        emitted
    }
}
