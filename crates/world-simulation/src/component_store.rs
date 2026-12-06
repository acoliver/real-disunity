use crate::handles::{Arena, Identity};
use crate::{ComponentDesc, ComponentSnapshot, LimitKind};

/// The only mutable owner of component snapshots. Callers can inspect entries, while writes use
/// operations that never lend a mutable component description.
#[derive(Clone)]
pub(crate) struct ComponentStore(Arena<ComponentSnapshot>);

impl ComponentStore {
    pub(crate) fn new(limit: u32) -> Self {
        Self(Arena::new(limit, LimitKind::Components))
    }

    pub(crate) fn vacancy(&self, world: u64) -> Result<Identity, crate::WorldError> {
        self.0.vacancy(world)
    }

    pub(crate) fn insert(&mut self, id: Identity, value: ComponentSnapshot) {
        self.0.insert(id, value);
    }

    pub(crate) fn get(&self, id: Identity) -> Option<&ComponentSnapshot> {
        self.0.get(id)
    }

    pub(crate) fn iter(
        &self,
        world: u64,
    ) -> impl Iterator<Item = (Identity, &ComponentSnapshot)> + '_ {
        self.0.iter(world)
    }

    pub(crate) fn check_additional(&self, count: usize) -> Result<(), crate::WorldError> {
        self.0.check_additional(count)
    }

    pub(crate) fn replace_desc(
        &mut self,
        id: Identity,
        desc: ComponentDesc,
    ) -> Option<ComponentDesc> {
        let slot = self.0.get_mut(id)?;
        Some(std::mem::replace(&mut slot.desc, desc))
    }

    pub(crate) fn remove(&mut self, id: Identity) {
        self.0.remove(id);
    }

    pub(crate) fn unwind_insert(&mut self, id: Identity) {
        self.0.unwind_insert(id);
    }
}
