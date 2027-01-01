use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use rustc_hash::FxHashMap;

use super::{MeshExtraction, MeshObject, renderers};
use crate::graphics::MaterialId;
use crate::presentation::dirty_owners::{dirty_owners, owner_components};
use crate::presentation_revisions::PresentationChange;
use crate::{
    ComponentHandle, ComponentSnapshot, MeshRenderer, ObjectHandle, PresentationChanges,
    PresentationCursor, PresentationKinds, RendererKind, WorldError,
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
    material_owners: FxHashMap<MaterialId, BTreeSet<ObjectHandle>>,
    dirty_materials: BTreeSet<MaterialId>,
    // Component handles sort by arena slot within a world, including after slot reuse.
    visible: BTreeMap<ComponentHandle, Arc<MeshObject>>,
    owners: FxHashMap<ObjectHandle, MeshOwner>,
    skin_users: FxHashMap<ObjectHandle, BTreeSet<ObjectHandle>>,
}

#[derive(Default)]
struct MeshOwner {
    visible: Vec<ComponentHandle>,
    skin_roots: BTreeSet<ObjectHandle>,
    material_ids: BTreeSet<MaterialId>,
}

type MeshUpdates = BTreeMap<ObjectHandle, OwnerUpdate>;

#[derive(Default)]
struct OwnerUpdate {
    visible: Vec<(ComponentHandle, Arc<MeshObject>)>,
    skin_roots: BTreeSet<ObjectHandle>,
    material_ids: BTreeSet<MaterialId>,
}

impl MeshObjectCache {
    pub(super) fn extract(
        &self,
        read: &mut MeshExtraction<'_>,
    ) -> Result<Vec<Arc<MeshObject>>, WorldError> {
        let mut cache = match self.0.lock() {
            Ok(cache) => cache,
            Err(poisoned) => {
                let mut cache = poisoned.into_inner();
                *cache = None;
                self.0.clear_poison();
                cache
            }
        };
        if let Some(cached) = cache.as_mut()
            && cached.mask == read.mask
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

    pub(crate) fn note_material_change(&mut self, id: MaterialId) {
        let cache = match self.0.get_mut() {
            Ok(cache) => cache,
            Err(poisoned) => {
                *poisoned.into_inner() = None;
                self.0.clear_poison();
                return;
            }
        };
        let Some(cached) = cache.as_mut() else {
            return;
        };
        cached.note_material_change(id);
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
        let mut owners = dirty_owners(read.world, changes, |object| self.skin_users.get(&object));
        for id in &self.dirty_materials {
            owners.extend(self.material_owners.get(id).into_iter().flatten().copied());
        }
        for owner in owners {
            let mut update = OwnerUpdate::default();
            for (component, renderer) in renderers(owner_components(read.world, owner)) {
                update.read(read, component, renderer)?;
            }
            updates.insert(owner, update);
        }
        self.apply(updates);
        self.dirty_materials.clear();
        self.cursor = cursor;
        Ok(())
    }

    fn note_material_change(&mut self, id: MaterialId) {
        if self.material_owners.contains_key(&id) {
            self.dirty_materials.insert(id);
        }
    }

    fn apply(&mut self, updates: MeshUpdates) {
        // Remove the entire dirty set first: a retired slot can be reused by another owner.
        for (&owner, update) in &updates {
            self.prepare_owner(owner, &update.material_ids);
        }
        for (owner, update) in updates {
            self.insert(owner, update);
        }
    }

    fn prepare_owner(&mut self, owner: ObjectHandle, next: &BTreeSet<MaterialId>) {
        let old = self.owners.remove(&owner).unwrap_or_default();
        // Unlike component slots, these subscriptions are keyed by owner, so we can
        // update them in place without copying the added IDs for the second pass.
        for &id in next.difference(&old.material_ids) {
            self.material_owners.entry(id).or_default().insert(owner);
        }
        for handle in old.visible {
            self.visible.remove(&handle);
        }
        for root in old.skin_roots {
            if let Some(users) = self.skin_users.get_mut(&root) {
                users.remove(&owner);
                if users.is_empty() {
                    self.skin_users.remove(&root);
                }
            }
        }
        for id in old.material_ids.difference(next) {
            if let Some(users) = self.material_owners.get_mut(id) {
                users.remove(&owner);
                if users.is_empty() {
                    self.material_owners.remove(id);
                }
            }
        }
    }

    fn insert(&mut self, owner: ObjectHandle, update: OwnerUpdate) {
        let material_ids = update.material_ids;
        if update.visible.is_empty() && update.skin_roots.is_empty() && material_ids.is_empty() {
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
                material_ids,
            },
        );
    }

    fn output(&self) -> Vec<Arc<MeshObject>> {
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
        self.material_ids.extend(
            renderer
                .slot_materials
                .iter()
                .take(renderer.material_count as usize)
                .flatten()
                .copied(),
        );
        // Keep root dependencies even for skins with no currently visible entry.
        if renderer.kind == RendererKind::Skinned
            && let Some(root) = renderer.skin.root
        {
            self.skin_roots.insert(root.bone);
        }
        if let Some(mesh) = read.entry(component.object, renderer)? {
            self.visible.push((component.handle, Arc::new(mesh)));
        }
        Ok(())
    }
}
