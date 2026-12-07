use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use rustc_hash::{FxHashMap, FxHashSet};

use super::{MeshExtraction, MeshObject, renderers};
use crate::presentation_revisions::PresentationChange;
use crate::{
    ComponentHandle, ComponentSnapshot, MeshRenderer, ObjectHandle, PresentationChanges,
    PresentationCursor, PresentationKind, PresentationKinds, RendererKind, World, WorldError,
};

/// Observation of committed world state, shared by callers of the immutable extraction API.
#[derive(Default)]
pub(crate) struct MeshObjectCache(Mutex<Option<CachedMeshes>>);

#[cfg(test)]
impl Clone for MeshObjectCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

#[derive(Default)]
struct CachedMeshes {
    cursor: PresentationCursor,
    mask: u32,
    material_epoch: u64,
    // Component handles sort by arena slot within a world, including after slot reuse.
    visible: BTreeMap<ComponentHandle, MeshObject>,
    owners: FxHashMap<ObjectHandle, MeshOwner>,
    skin_users: FxHashMap<ObjectHandle, BTreeSet<ObjectHandle>>,
}

#[derive(Default)]
struct MeshOwner {
    visible: Vec<ComponentHandle>,
    skin_roots: BTreeSet<ObjectHandle>,
}

type MeshUpdates = BTreeMap<ObjectHandle, OwnerUpdate>;

#[derive(Default)]
struct OwnerUpdate {
    visible: Vec<(ComponentHandle, MeshObject)>,
    skin_roots: BTreeSet<ObjectHandle>,
}

impl MeshObjectCache {
    pub(super) fn extract(
        &self,
        read: &mut MeshExtraction<'_>,
    ) -> Result<Vec<MeshObject>, WorldError> {
        let mut cache = self.0.lock().expect("mesh extraction cache lock poisoned");
        if let Some(cached) = cache.as_mut()
            && cached.mask == read.mask
            && cached.material_epoch == read.world.mesh_material_epoch()
            && let PresentationChanges::Changes { cursor, changes } = read
                .world
                .changes_since(cached.cursor, PresentationKinds::ALL)
            && cached.refresh(read, cursor, &changes).is_ok()
        {
            return Ok(cached.output());
        }
        // A failed delta is also read in full component order so errors retain their precedence.
        let rebuilt = CachedMeshes::rebuild(read)?;
        let output = rebuilt.output();
        *cache = Some(rebuilt);
        Ok(output)
    }
}

impl CachedMeshes {
    fn rebuild(read: &mut MeshExtraction<'_>) -> Result<Self, WorldError> {
        let world = read.world;
        let mut updates = MeshUpdates::new();
        for (component, renderer) in renderers(world.published_components()) {
            updates
                .entry(component.object)
                .or_default()
                .read(read, component, renderer)?;
        }
        let mut cached = Self {
            cursor: PresentationCursor(world.next_presentation_change),
            mask: read.mask,
            material_epoch: world.mesh_material_epoch(),
            ..Self::default()
        };
        cached.apply(updates);
        Ok(cached)
    }

    fn refresh(
        &mut self,
        read: &mut MeshExtraction<'_>,
        cursor: PresentationCursor,
        changes: &[PresentationChange],
    ) -> Result<(), WorldError> {
        let mut updates = MeshUpdates::new();
        for owner in self.dirty_owners(read.world, changes) {
            let mut update = OwnerUpdate::default();
            for (component, renderer) in renderers(owner_components(read.world, owner)) {
                update.read(read, component, renderer)?;
            }
            updates.insert(owner, update);
        }
        self.apply(updates);
        self.cursor = cursor;
        Ok(())
    }

    fn dirty_owners(
        &self,
        world: &World,
        changes: &[PresentationChange],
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
            if let Some(users) = self.skin_users.get(&object) {
                dirty.extend(users);
            }
        }
        dirty
    }

    fn apply(&mut self, updates: MeshUpdates) {
        // Remove the entire dirty set first: a retired slot can be reused by another owner.
        for &owner in updates.keys() {
            self.remove(owner);
        }
        for (owner, update) in updates {
            self.insert(owner, update);
        }
    }

    fn remove(&mut self, owner: ObjectHandle) {
        if let Some(old) = self.owners.remove(&owner) {
            for handle in old.visible {
                self.visible.remove(&handle);
            }
            for root in old.skin_roots {
                let users = self.skin_users.get_mut(&root).expect("indexed skin root");
                users.remove(&owner);
                if users.is_empty() {
                    self.skin_users.remove(&root);
                }
            }
        }
    }

    fn insert(&mut self, owner: ObjectHandle, update: OwnerUpdate) {
        if update.visible.is_empty() && update.skin_roots.is_empty() {
            return;
        }
        for &root in &update.skin_roots {
            self.skin_users.entry(root).or_default().insert(owner);
        }
        let visible = update.visible.iter().map(|(handle, _)| *handle).collect();
        self.visible.extend(update.visible);
        self.owners.insert(
            owner,
            MeshOwner {
                visible,
                skin_roots: update.skin_roots,
            },
        );
    }

    fn output(&self) -> Vec<MeshObject> {
        self.visible.values().cloned().collect()
    }
}

impl OwnerUpdate {
    fn read(
        &mut self,
        read: &mut MeshExtraction<'_>,
        component: &ComponentSnapshot,
        renderer: &MeshRenderer,
    ) -> Result<(), WorldError> {
        // Keep root dependencies even for skins with no currently visible entry.
        if renderer.kind == RendererKind::Skinned
            && let Some(root) = renderer.skin.root
        {
            self.skin_roots.insert(root.bone);
        }
        if let Some(mesh) = read.entry(component.object, renderer)? {
            self.visible.push((component.handle, mesh));
        }
        Ok(())
    }
}

fn owner_components(
    world: &World,
    owner: ObjectHandle,
) -> impl Iterator<Item = &ComponentSnapshot> {
    // A deletion event can describe a component, so only a stale object drops the whole owner.
    world
        .live_object(owner)
        .ok()
        .filter(|_| !world.is_unpublished(owner))
        .into_iter()
        .flat_map(|object| &object.components)
        .filter_map(|handle| world.component_store().get(handle.0))
}
