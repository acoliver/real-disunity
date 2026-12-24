//! What the scene tables remember about the objects of the last frame, so that an update visits
//! the objects that changed and not every object the frame lists.
//!
//! Each listed object has an entry holding the view the tables last prepared it from and what it
//! adds to the census. Entries live in a slab and a list in frame order points at them, so a
//! frame whose objects keep their places is checked by walking the two lists together, with no
//! table lookup. An object that moved in the list is found by identity. The tables place again
//! only the objects the walk marks:
//!
//! - an object that is new or whose view differs from its entry,
//! - an object using a texture the frame reports as changed,
//! - an object whose mesh content has appeared or gone since the last frame,
//! - an object the viewer does not show, because it is tried again every frame: its mesh may
//!   have arrived, and an unplaceable one is reported every frame.
//!
//! A frame that lists an identity twice is read as its last listing.

use rustc_hash::{FxHashMap, FxHashSet};
use worldrunner_disunity_runtime::MeshObjectView;

use crate::{
    scene_census::{Counted, FrameCensus},
    scene_tables::{Changes, FrameContent},
};

/// Work counters the tests read to show how much of the frame an update touched.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Probes {
    /// Times an object's slots were read for their textures.
    pub(crate) slot_scans: usize,
    /// Lookups in a table keyed by object identity.
    pub(crate) lookups: usize,
}

struct Entry {
    view: MeshObjectView,
    /// The frame that last listed the object.
    stamp: u64,
    /// The frame that last marked the object for placing.
    marked: u64,
    /// The object's index in the last frame's list.
    position: usize,
    counted: Counted,
}

/// The objects using one player mesh, and whether the mesh had content when last looked at.
struct MeshUsers {
    present: bool,
    users: FxHashSet<usize>,
}

#[derive(Default)]
pub(crate) struct FrameTracker {
    entries: Vec<Option<Entry>>,
    free: Vec<usize>,
    by_identity: FxHashMap<u64, usize>,
    /// The last frame's objects in its order, each with the slab slot of its entry.
    order: Vec<(u64, usize)>,
    next_order: Vec<(u64, usize)>,
    /// Whether this walk found an object away from its place in the last frame's list.
    reordered: bool,
    texture_users: FxHashMap<u64, FxHashSet<usize>>,
    mesh_users: FxHashMap<u64, MeshUsers>,
    /// The entries whose object the viewer does not show.
    unplaced: FxHashSet<usize>,
    generation: u64,
    /// The entries to place again, as (position, slot).
    marked: Vec<(usize, usize)>,
    census: FrameCensus,
    #[cfg(test)]
    pub(crate) probes: Probes,
}

fn textures_of(view: &MeshObjectView) -> impl Iterator<Item = u64> + '_ {
    view.slots.iter().map(|slot| slot.texture)
}

fn entry_mut(entries: &mut [Option<Entry>], slot: usize) -> &mut Entry {
    entries[slot]
        .as_mut()
        .expect("a listed slot holds an entry")
}

/// Marks the entry at `slot` for placing once in the frame `generation`.
fn mark(
    entries: &mut [Option<Entry>],
    marked: &mut Vec<(usize, usize)>,
    generation: u64,
    slot: usize,
) {
    let entry = entry_mut(entries, slot);
    if entry.marked != generation {
        entry.marked = generation;
        marked.push((entry.position, slot));
    }
}

impl FrameTracker {
    /// The census of the objects the last update listed.
    pub(crate) fn census(&self) -> &FrameCensus {
        &self.census
    }

    /// Whether an object with this identity is in the last frame.
    pub(crate) fn contains(&self, identity: u64) -> bool {
        self.by_identity.contains_key(&identity)
    }

    /// Forgets every object, so the next frame places all of them.
    pub(crate) fn reset(&mut self) {
        self.entries.clear();
        self.free.clear();
        self.by_identity.clear();
        self.order.clear();
        self.texture_users.clear();
        self.mesh_users.clear();
        self.unplaced.clear();
        self.census = FrameCensus::default();
    }

    /// Compares the frame's objects with the last frame's, marks the ones to place and returns
    /// the identities of the objects the frame no longer lists.
    pub(crate) fn observe(
        &mut self,
        objects: &[MeshObjectView],
        content: &impl FrameContent,
        changes: &Changes,
    ) -> Vec<u64> {
        self.generation += 1;
        self.marked.clear();
        self.next_order.clear();
        self.reordered = objects.len() != self.order.len();
        for (position, view) in objects.iter().enumerate() {
            let slot = self.visit(position, view, content);
            self.next_order.push((view.object, slot));
        }
        std::mem::swap(&mut self.order, &mut self.next_order);
        let gone = if self.reordered {
            self.sweep()
        } else {
            Vec::new()
        };
        self.mark_users(content, changes);
        gone
    }

    /// The entries to place, in the frame's order, as (position, slot).
    pub(crate) fn take_marked(&mut self) -> Vec<(usize, usize)> {
        let mut marked = std::mem::take(&mut self.marked);
        for (position, slot) in &mut marked {
            *position = entry_mut(&mut self.entries, *slot).position;
        }
        marked.sort_unstable();
        marked
    }

    /// Gives back the list [`FrameTracker::take_marked`] returned, keeping its capacity.
    pub(crate) fn recycle(&mut self, mut marked: Vec<(usize, usize)>) {
        marked.clear();
        self.marked = marked;
    }

    /// Records what placing the entry at `slot` produced.
    pub(crate) fn record(&mut self, slot: usize, counted: Counted, shown: bool) {
        let entry = entry_mut(&mut self.entries, slot);
        let before = std::mem::replace(&mut entry.counted, counted);
        self.census.uncount(before);
        self.census.count(counted);
        if shown {
            self.unplaced.remove(&slot);
        } else {
            self.unplaced.insert(slot);
        }
    }

    /// The slot of the entry for the object at `position` of the frame, brought up to date.
    fn visit(
        &mut self,
        position: usize,
        view: &MeshObjectView,
        content: &impl FrameContent,
    ) -> usize {
        let Some(slot) = self.locate(position, view.object) else {
            return self.insert(position, view, content);
        };
        let generation = self.generation;
        let entry = entry_mut(&mut self.entries, slot);
        entry.stamp = generation;
        entry.position = position;
        if entry.view != *view {
            self.replace_view(slot, view, content);
        }
        slot
    }

    /// The slot of the object's entry, from the same place in the last frame's list when the
    /// object is still there and by identity when it is not.
    fn locate(&mut self, position: usize, identity: u64) -> Option<usize> {
        if let Some(&(held, slot)) = self.order.get(position)
            && held == identity
        {
            return Some(slot);
        }
        self.reordered = true;
        #[cfg(test)]
        {
            self.probes.lookups += 1;
        }
        self.by_identity.get(&identity).copied()
    }

    fn insert(
        &mut self,
        position: usize,
        view: &MeshObjectView,
        content: &impl FrameContent,
    ) -> usize {
        let entry = Entry {
            view: view.clone(),
            stamp: self.generation,
            marked: 0,
            position,
            counted: Counted::Nothing,
        };
        let slot = if let Some(slot) = self.free.pop() {
            self.entries[slot] = Some(entry);
            slot
        } else {
            self.entries.push(Some(entry));
            self.entries.len() - 1
        };
        self.by_identity.insert(view.object, slot);
        self.index_view(slot, view, content);
        self.unplaced.insert(slot);
        mark(&mut self.entries, &mut self.marked, self.generation, slot);
        slot
    }

    /// Takes `view` as the entry's view and marks it for placing.
    fn replace_view(&mut self, slot: usize, view: &MeshObjectView, content: &impl FrameContent) {
        #[cfg(test)]
        {
            self.probes.slot_scans += 1;
        }
        let entry = entry_mut(&mut self.entries, slot);
        let same_textures = textures_of(&entry.view).eq(textures_of(view));
        let same_mesh = entry.view.mesh == view.mesh;
        if same_textures && same_mesh {
            entry.view.clone_from(view);
        } else {
            let old = std::mem::replace(&mut entry.view, view.clone());
            self.unindex_view(slot, &old, !same_textures, !same_mesh);
            self.index_view_parts(slot, view, content, !same_textures, !same_mesh);
        }
        mark(&mut self.entries, &mut self.marked, self.generation, slot);
    }

    fn index_view(&mut self, slot: usize, view: &MeshObjectView, content: &impl FrameContent) {
        #[cfg(test)]
        {
            self.probes.slot_scans += 1;
        }
        self.index_view_parts(slot, view, content, true, true);
    }

    fn index_view_parts(
        &mut self,
        slot: usize,
        view: &MeshObjectView,
        content: &impl FrameContent,
        textures: bool,
        mesh: bool,
    ) {
        if textures {
            for texture in textures_of(view) {
                self.texture_users.entry(texture).or_default().insert(slot);
            }
        }
        if mesh {
            self.mesh_users
                .entry(view.mesh)
                .or_insert_with(|| MeshUsers {
                    present: content.mesh(view.mesh).is_some(),
                    users: FxHashSet::default(),
                })
                .users
                .insert(slot);
        }
    }

    fn unindex_view(&mut self, slot: usize, view: &MeshObjectView, textures: bool, mesh: bool) {
        if textures {
            for texture in textures_of(view) {
                if let Some(users) = self.texture_users.get_mut(&texture) {
                    users.remove(&slot);
                    if users.is_empty() {
                        self.texture_users.remove(&texture);
                    }
                }
            }
        }
        if mesh && let Some(held) = self.mesh_users.get_mut(&view.mesh) {
            held.users.remove(&slot);
            if held.users.is_empty() {
                self.mesh_users.remove(&view.mesh);
            }
        }
    }

    /// Drops the entries of the objects the frame no longer lists, which are the ones the walk
    /// did not stamp, and returns their identities.
    fn sweep(&mut self) -> Vec<u64> {
        let mut gone = Vec::new();
        let last = std::mem::take(&mut self.next_order);
        for &(_, slot) in &last {
            let stale =
                matches!(&self.entries[slot], Some(entry) if entry.stamp != self.generation);
            if stale {
                gone.push(self.remove(slot));
            }
        }
        self.next_order = last;
        gone
    }

    fn remove(&mut self, slot: usize) -> u64 {
        let entry = self.entries[slot]
            .take()
            .expect("a stale slot holds an entry");
        self.unindex_view(slot, &entry.view, true, true);
        self.by_identity.remove(&entry.view.object);
        self.unplaced.remove(&slot);
        self.census.uncount(entry.counted);
        self.free.push(slot);
        entry.view.object
    }

    /// Marks the objects that must be placed again though their views are the same: the users
    /// of changed textures and of meshes whose content appeared or went, and the objects the
    /// viewer does not show.
    fn mark_users(&mut self, content: &impl FrameContent, changes: &Changes) {
        let Self {
            entries,
            texture_users,
            mesh_users,
            unplaced,
            marked,
            generation,
            ..
        } = self;
        for texture in &changes.textures {
            for &slot in texture_users.get(texture).into_iter().flatten() {
                mark(entries, marked, *generation, slot);
            }
        }
        for (&identity, held) in mesh_users.iter_mut() {
            let present = content.mesh(identity).is_some();
            if present != held.present {
                held.present = present;
                for &slot in &held.users {
                    mark(entries, marked, *generation, slot);
                }
            }
        }
        for &slot in unplaced.iter() {
            mark(entries, marked, *generation, slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use worldrunner_disunity_runtime::{MeshObjectView, MeshSlot};
    use worldrunner_render_plan::{SceneMesh, SceneTexture};

    use super::FrameTracker;
    use crate::{
        scene_census::Counted,
        scene_tables::{Changes, FrameContent},
    };

    struct Content;

    impl FrameContent for Content {
        fn mesh(&self, _identity: u64) -> Option<&SceneMesh> {
            None
        }

        fn texture(&self, _identity: u64) -> Option<&SceneTexture> {
            None
        }
    }

    fn object(identity: u64) -> MeshObjectView {
        MeshObjectView {
            object: identity,
            mesh: identity,
            local_to_world: [1.0; 16],
            slots: std::sync::Arc::from([MeshSlot {
                color: [1.0; 4],
                texture: 0,
            }]),
        }
    }

    fn record_marked(tracker: &mut FrameTracker) {
        for (_, slot) in tracker.take_marked() {
            tracker.record(slot, Counted::Nothing, false);
        }
    }

    #[test]
    fn duplicate_identity_is_removed_once_before_reusing_distinct_slots() {
        let content = Content;
        let changes = Changes::default();
        let mut tracker = FrameTracker::default();
        tracker.observe(&[object(1), object(1)], &content, &changes);
        record_marked(&mut tracker);

        let removed = tracker.observe(&[], &content, &changes);
        assert_eq!(removed, [1]);
        record_marked(&mut tracker);

        let last = [object(2), object(3)];
        tracker.observe(&last, &content, &changes);
        let slots: Vec<_> = tracker.order.iter().map(|(_, slot)| *slot).collect();
        assert_eq!(slots.len(), 2);
        assert_ne!(slots[0], slots[1]);
        record_marked(&mut tracker);

        let mut fresh = FrameTracker::default();
        fresh.observe(&last, &content, &changes);
        record_marked(&mut fresh);
        assert_eq!(tracker.census(), fresh.census());
    }
}
