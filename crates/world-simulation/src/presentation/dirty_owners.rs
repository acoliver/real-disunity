//! Which objects a batch of presentation changes can change the extraction of, shared by the
//! caches that keep one extraction result per owner object.
use std::collections::BTreeSet;

use rustc_hash::FxHashSet;

use crate::presentation_revisions::PresentationChange;
use crate::{ComponentSnapshot, ObjectHandle, PresentationKind, World};

/// The owners to read again after `changes`. A render or enabled change touches its object. A
/// transform, hierarchy, activity or rect change reaches the object's whole subtree, and
/// `dependents` adds the owners that read an object from elsewhere (a skin's root bone).
pub(super) fn dirty_owners<'a>(
    world: &World,
    changes: &[PresentationChange],
    dependents: impl Fn(ObjectHandle) -> Option<&'a BTreeSet<ObjectHandle>>,
) -> FxHashSet<ObjectHandle> {
    use PresentationKind::{Activity, Enabled, Hierarchy, Rect, Render, Transform};
    let mut pending = Vec::new();
    let mut dirty = FxHashSet::default();
    for change in changes {
        match change.kind {
            Transform | Hierarchy | Activity | Rect => pending.push(change.object),
            Enabled | Render => {
                dirty.insert(change.object);
            }
        }
    }
    let mut expanded = FxHashSet::default();
    while let Some(object) = pending.pop() {
        if !expanded.insert(object) {
            continue;
        }
        dirty.insert(object);
        if let Ok(stored) = world.live_object(object) {
            pending.extend(stored.children.iter().copied());
        }
        if let Some(users) = dependents(object) {
            dirty.extend(users);
        }
    }
    dirty
}

/// The published components of a live owner. A deletion event can describe a component, so only
/// a stale object drops the whole owner.
pub(crate) fn owner_components(
    world: &World,
    owner: ObjectHandle,
) -> impl Iterator<Item = &ComponentSnapshot> {
    world
        .live_object(owner)
        .ok()
        .filter(|_| !world.is_unpublished(owner))
        .into_iter()
        .flat_map(|object| &object.components)
        .filter_map(|handle| world.component_store().get(handle.0))
}
