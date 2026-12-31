#[cfg(feature = "ui")]
use crate::graphics::MaterialId;
use crate::handles::{Arena, Identity};
use crate::{ComponentDesc, ComponentSnapshot, LimitKind};
#[cfg(feature = "ui")]
use crate::{ComponentHandle, ObjectHandle};
#[cfg(feature = "ui")]
use std::collections::BTreeMap;

/// The only mutable owner of component snapshots. Callers can inspect entries, while writes use
/// operations that never lend a mutable component description.
#[derive(Clone)]
pub(crate) struct ComponentStore {
    arena: Arena<ComponentSnapshot>,
    /// The stored components that are cameras. Every insert, replace and removal maintains it,
    /// so camera questions visit the few cameras instead of scanning the whole store.
    cameras: std::collections::BTreeSet<Identity>,
    /// The stored global 2D lights, kept the same way, so lighting reads the few lights instead
    /// of walking the whole store.
    global_lights: std::collections::BTreeSet<Identity>,
    lights: std::collections::BTreeSet<Identity>,
    #[cfg(feature = "ui")]
    // Component identity preserves arena slot order and distinguishes pending retirements.
    material_renderers: BTreeMap<MaterialId, BTreeMap<ComponentHandle, ObjectHandle>>,
    /// How many components have left the store. It only grows, so a holder of component handles
    /// can tell whether any handle may have become stale since it last looked.
    removals: u64,
}

impl ComponentStore {
    pub(crate) fn new(limit: u32) -> Self {
        Self {
            arena: Arena::new(limit, LimitKind::Components),
            cameras: std::collections::BTreeSet::new(),
            global_lights: std::collections::BTreeSet::new(),
            lights: std::collections::BTreeSet::new(),
            #[cfg(feature = "ui")]
            material_renderers: BTreeMap::new(),
            removals: 0,
        }
    }

    pub(crate) fn removals(&self) -> u64 {
        self.removals
    }

    pub(crate) fn vacancy(&self, world: u64) -> Result<Identity, crate::WorldError> {
        self.arena.vacancy(world)
    }

    pub(crate) fn insert(&mut self, id: Identity, value: ComponentSnapshot) {
        #[cfg(feature = "ui")]
        for material in world_materials(&value.desc).into_iter().flatten() {
            self.bind_renderer(material, value.handle, value.object);
        }
        track(&mut self.cameras, id, false, is_camera(&value.desc));
        track(
            &mut self.global_lights,
            id,
            false,
            is_global_light(&value.desc),
        );
        track(&mut self.lights, id, false, is_light(&value.desc));
        self.arena.insert(id, value);
    }

    pub(crate) fn get(&self, id: Identity) -> Option<&ComponentSnapshot> {
        self.arena.get(id)
    }

    pub(crate) fn iter(
        &self,
        world: u64,
    ) -> impl Iterator<Item = (Identity, &ComponentSnapshot)> + '_ {
        self.arena.iter(world)
    }

    pub(crate) fn check_additional(&self, count: usize) -> Result<(), crate::WorldError> {
        self.arena.check_additional(count)
    }

    /// The identities of the stored cameras.
    pub(crate) fn camera_ids(&self) -> impl Iterator<Item = Identity> + '_ {
        self.cameras.iter().copied()
    }

    /// The identities of the stored global 2D lights, in arena order.
    pub(crate) fn global_light_ids(&self) -> impl Iterator<Item = Identity> + '_ {
        self.global_lights.iter().copied()
    }

    /// The identities of the stored 3D lights, in arena order.
    pub(crate) fn light_ids(&self) -> impl Iterator<Item = Identity> + '_ {
        self.lights.iter().copied()
    }

    pub(crate) fn replace_desc(
        &mut self,
        id: Identity,
        desc: &ComponentDesc,
    ) -> Option<ComponentDesc> {
        let slot = self.arena.get_mut(id)?;
        let previous = std::mem::replace(&mut slot.desc, desc.clone());
        track(&mut self.cameras, id, is_camera(&previous), is_camera(desc));
        track(
            &mut self.global_lights,
            id,
            is_global_light(&previous),
            is_global_light(desc),
        );
        track(&mut self.lights, id, is_light(&previous), is_light(desc));
        #[cfg(feature = "ui")]
        {
            let (handle, owner) = (slot.handle, slot.object);
            let (before, after) = (world_materials(&previous), world_materials(&slot.desc));
            for material in before
                .into_iter()
                .flatten()
                .filter(|m| !after.contains(&Some(*m)))
            {
                self.unbind_renderer(material, handle);
            }
            for material in after
                .into_iter()
                .flatten()
                .filter(|m| !before.contains(&Some(*m)))
            {
                self.bind_renderer(material, handle, owner);
            }
        }
        Some(previous)
    }

    pub(crate) fn remove(&mut self, id: Identity) {
        #[cfg(feature = "ui")]
        self.unbind_stored_renderer(id);
        self.cameras.remove(&id);
        self.global_lights.remove(&id);
        self.lights.remove(&id);
        self.arena.remove(id);
        self.removals += 1;
    }

    pub(crate) fn unwind_insert(&mut self, id: Identity) {
        #[cfg(feature = "ui")]
        self.unbind_stored_renderer(id);
        self.cameras.remove(&id);
        self.global_lights.remove(&id);
        self.lights.remove(&id);
        self.arena.unwind_insert(id);
        self.removals += 1;
    }

    #[cfg(feature = "ui")]
    fn unbind_stored_renderer(&mut self, id: Identity) {
        let Some((handle, materials)) = self.arena.get(id).map(|component| {
            (
                component.handle,
                world_materials(&component.desc)
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>(),
            )
        }) else {
            return;
        };
        for material in materials {
            self.unbind_renderer(material, handle);
        }
    }

    #[cfg(feature = "ui")]
    fn bind_renderer(
        &mut self,
        material: MaterialId,
        handle: ComponentHandle,
        owner: ObjectHandle,
    ) {
        self.material_renderers
            .entry(material)
            .or_default()
            .insert(handle, owner);
    }

    #[cfg(feature = "ui")]
    fn unbind_renderer(&mut self, material: MaterialId, handle: ComponentHandle) {
        if let std::collections::btree_map::Entry::Occupied(mut entry) =
            self.material_renderers.entry(material)
        {
            entry.get_mut().remove(&handle);
            if entry.get().is_empty() {
                entry.remove();
            }
        }
    }

    #[cfg(feature = "ui")]
    pub(crate) fn material_renderer_owners(&self, material: MaterialId) -> Vec<ObjectHandle> {
        self.material_renderers
            .get(&material)
            .into_iter()
            .flat_map(|owners| owners.values().copied())
            .collect()
    }

    #[cfg(feature = "ui")]
    pub(crate) fn forget_material_renderers(&mut self, material: MaterialId) {
        self.material_renderers.remove(&material);
    }
}

/// The world materials a component holds: main slot 0 and pop slot 0, each once when both
/// hold the same material.
#[cfg(feature = "ui")]
fn world_materials(desc: &ComponentDesc) -> [Option<MaterialId>; 2] {
    let ComponentDesc::CanvasRenderer(renderer) = desc else {
        return [None, None];
    };
    let pop = (renderer.pop_world_material != renderer.world_material)
        .then_some(renderer.pop_world_material)
        .flatten();
    [renderer.world_material, pop]
}

fn is_camera(desc: &ComponentDesc) -> bool {
    matches!(desc, ComponentDesc::Camera(_))
}

fn is_global_light(desc: &ComponentDesc) -> bool {
    matches!(desc, ComponentDesc::GlobalLight2d(_))
}

fn is_light(desc: &ComponentDesc) -> bool {
    matches!(desc, ComponentDesc::Light(_))
}

/// Keeps `index` holding `id` exactly while the component is of the indexed kind.
fn track(index: &mut std::collections::BTreeSet<Identity>, id: Identity, was: bool, now: bool) {
    match (was, now) {
        (false, true) => {
            index.insert(id);
        }
        (true, false) => {
            index.remove(&id);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handles::Identity;
    use crate::world::ComponentSnapshot;
    use crate::{ComponentHandle, ObjectHandle, presentation::Camera};

    fn snapshot(desc: ComponentDesc) -> ComponentSnapshot {
        let handle = ComponentHandle(Identity {
            world: 1,
            slot: 0,
            generation: 1,
        });
        let object = ObjectHandle(Identity {
            world: 1,
            slot: 0,
            generation: 1,
        });
        ComponentSnapshot {
            handle,
            object,
            desc,
        }
    }

    fn camera() -> ComponentDesc {
        ComponentDesc::Camera(Camera::default())
    }

    fn light() -> ComponentDesc {
        ComponentDesc::Light(crate::presentation::Light::default())
    }

    #[test]
    fn the_camera_count_tracks_insert_replace_and_remove() {
        let mut store = ComponentStore::new(16);
        let id = Identity {
            world: 1,
            slot: 0,
            generation: 1,
        };
        assert!(store.camera_ids().next().is_none());
        store.insert(id, snapshot(camera()));
        assert!(store.camera_ids().next().is_some());
        store.replace_desc(id, &light()).unwrap();
        assert!(
            store.camera_ids().next().is_none(),
            "a camera replaced by a light leaves the count"
        );
        store.insert(id, snapshot(camera()));
        assert!(store.camera_ids().next().is_some());
        store.remove(id);
        assert!(store.camera_ids().next().is_none());
    }

    fn global_light() -> ComponentDesc {
        ComponentDesc::GlobalLight2d(crate::presentation::GlobalLight2d::default())
    }

    #[test]
    fn the_global_light_index_tracks_insert_replace_remove_and_unwind() {
        let mut store = ComponentStore::new(16);
        let id = Identity {
            world: 1,
            slot: 0,
            generation: 1,
        };
        assert!(store.global_light_ids().next().is_none());
        store.insert(id, snapshot(global_light()));
        assert_eq!(store.global_light_ids().collect::<Vec<_>>(), vec![id]);
        store.replace_desc(id, &global_light()).unwrap();
        assert_eq!(store.global_light_ids().count(), 1);
        store.replace_desc(id, &light()).unwrap();
        assert!(store.global_light_ids().next().is_none());
        assert!(store.light_ids().eq([id]));
        store.replace_desc(id, &global_light()).unwrap();
        assert!(store.light_ids().next().is_none());
        assert_eq!(store.global_light_ids().count(), 1);
        store.remove(id);
        assert!(store.global_light_ids().next().is_none());
        store.insert(id, snapshot(global_light()));
        store.unwind_insert(id);
        assert!(store.global_light_ids().next().is_none());
        store.insert(id, snapshot(light()));
        assert!(store.light_ids().eq([id]));
        store.unwind_insert(id);
        assert!(store.light_ids().next().is_none());
    }

    #[test]
    fn the_camera_count_tracks_unwind_of_an_insert() {
        let mut store = ComponentStore::new(16);
        let id = Identity {
            world: 1,
            slot: 0,
            generation: 1,
        };
        store.insert(id, snapshot(camera()));
        assert!(store.camera_ids().next().is_some());
        store.unwind_insert(id);
        assert!(
            store.camera_ids().next().is_none(),
            "unwinding an insert leaves no camera counted"
        );
    }
}
