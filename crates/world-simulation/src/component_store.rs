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
    #[cfg(feature = "ui")]
    // Component identity preserves arena slot order and distinguishes pending retirements.
    material_renderers: BTreeMap<MaterialId, BTreeMap<ComponentHandle, ObjectHandle>>,
}

impl ComponentStore {
    pub(crate) fn new(limit: u32) -> Self {
        Self {
            arena: Arena::new(limit, LimitKind::Components),
            #[cfg(feature = "ui")]
            material_renderers: BTreeMap::new(),
        }
    }

    pub(crate) fn vacancy(&self, world: u64) -> Result<Identity, crate::WorldError> {
        self.arena.vacancy(world)
    }

    pub(crate) fn insert(&mut self, id: Identity, value: ComponentSnapshot) {
        #[cfg(feature = "ui")]
        if let Some(material) = world_material(&value.desc) {
            self.bind_renderer(material, value.handle, value.object);
        }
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

    pub(crate) fn replace_desc(
        &mut self,
        id: Identity,
        desc: ComponentDesc,
    ) -> Option<ComponentDesc> {
        let slot = self.arena.get_mut(id)?;
        let previous = std::mem::replace(&mut slot.desc, desc);
        #[cfg(feature = "ui")]
        {
            let (handle, owner) = (slot.handle, slot.object);
            let (before, after) = (world_material(&previous), world_material(&slot.desc));
            if before != after {
                if let Some(material) = before {
                    self.unbind_renderer(material, handle);
                }
                if let Some(material) = after {
                    self.bind_renderer(material, handle, owner);
                }
            }
        }
        Some(previous)
    }

    pub(crate) fn remove(&mut self, id: Identity) {
        #[cfg(feature = "ui")]
        self.unbind_stored_renderer(id);
        self.arena.remove(id);
    }

    pub(crate) fn unwind_insert(&mut self, id: Identity) {
        #[cfg(feature = "ui")]
        self.unbind_stored_renderer(id);
        self.arena.unwind_insert(id);
    }

    #[cfg(feature = "ui")]
    fn unbind_stored_renderer(&mut self, id: Identity) {
        if let Some(component) = self.arena.get(id)
            && let Some(material) = world_material(&component.desc)
        {
            self.unbind_renderer(material, component.handle);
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

#[cfg(feature = "ui")]
fn world_material(desc: &ComponentDesc) -> Option<MaterialId> {
    match desc {
        ComponentDesc::CanvasRenderer(renderer) => renderer.world_material,
        _ => None,
    }
}
