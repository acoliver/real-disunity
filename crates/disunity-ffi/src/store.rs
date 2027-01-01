use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use worldrunner_world_simulation::{
    ObjectDesc, ObjectHandle, PresentationRevisions, World, WorldSettings,
    presentation::mesh_objects::MeshObject,
};

use crate::DisunityCommand;

#[derive(Debug)]
pub(crate) enum AllocationError {
    InvalidWorld,
    HandleCapacity,
    Native(worldrunner_world_simulation::WorldError),
}

pub(crate) struct Session {
    pub native: World,
    pub presentation:
        Option<worldrunner_world_simulation::presentation::extraction::WorldRenderPlan>,
    /// The last full extraction's world picture before the UI was composed over it, which a
    /// UI-only prepare composes the new UI over again.
    pub world_plan: Option<worldrunner_world_simulation::presentation::extraction::WorldRenderPlan>,
    pub prepared_stamp: Option<crate::presentation::PreparedStamp>,
    /// How the last prepare against a base went, kept only while the update is profiled.
    pub prepare_profile: Option<crate::presentation_profile::PrepareProfile>,
    /// How many times a prepare extracted the whole frame, for tests of the partial paths.
    #[cfg(test)]
    pub full_extractions: u64,
    pub ui_presentation:
        Option<std::sync::Arc<worldrunner_world_simulation::ui::presentation::UiPresentation>>,
    pub physics_materials:
        BTreeMap<u64, worldrunner_world_simulation::physics2d::PhysicsMaterialHandle>,
    pub fonts: worldrunner_world_simulation::ui::FontBook,
    pub font_ids: BTreeMap<u64, worldrunner_world_simulation::FontId>,
    pub textures: crate::textures::TextureStore,
    pub meshes: crate::meshes::MeshStore,
    /// Version identities currently retained for draws taken by the last graphics snapshot.
    pub mesh_versions: std::collections::BTreeSet<u64>,
    /// The next per-draw mesh identity, never reused during this session.
    next_mesh_version: u64,
    /// The mesh renderers the last prepared frame shows.
    pub mesh_objects: Vec<Arc<MeshObject>>,
    /// The lights the last prepared frame shows.
    pub lights: Vec<worldrunner_world_simulation::presentation::light_views::LightView>,
    /// The renderShadows setting of the camera the last prepared frame presents, none when it
    /// presents no camera or the camera has no camera data.
    pub render_shadows: Option<bool>,
    pub faces: worldrunner_world_simulation::ui::FaceBook,
    pub clones: BTreeMap<u64, crate::cloning::PendingClone>,
    pub constructions: BTreeMap<u64, crate::construction::PendingConstruction>,
    pub dispatch: crate::scheduling::Dispatch,
    /// The batch draw lists earlier calls decoded, which repeated calls share.
    pub(crate) batch_lists: crate::graphics_batch::BatchLists,
    pub objects: crate::object_ids::ObjectIds,
    pub rect_size_snapshot: Vec<crate::ui::DisunityRectSizeChange>,
    pub pending_commands: Vec<DisunityCommand>,
    /// The property values written to the draw scope since the last mesh draw call, which that
    /// call takes as its draw's own block.
    pub draw_block: worldrunner_world_simulation::graphics::ShaderProperties,
    /// The host's GPU flush callback and whether it is running.
    pub gpu_flush: Option<crate::gpu_flush::GpuFlushHook>,
    pub flushing: bool,
    pub last_error: Option<String>,
}

struct Entry {
    handle: u64,
    session: Session,
}

pub(crate) struct Store {
    worlds: Vec<Option<Entry>>,
    next_handle: u64,
    /// The worlds that ended because a panic unwound through the store lock.
    ended_by_panic: Vec<u64>,
    /// The GPU flush callback a world made from now on starts with.
    pub(crate) default_gpu_flush: Option<crate::gpu_flush::GpuFlushHook>,
}

/// The worlds publish here so foreign readers can keep one address across world unloads.
pub(crate) static PRESENTATION_REVISIONS: PresentationRevisions = PresentationRevisions::new();

static STORE: Mutex<Store> = Mutex::new(Store {
    worlds: Vec::new(),
    next_handle: 1,
    ended_by_panic: Vec::new(),
    default_gpu_flush: None,
});

#[cfg(test)]
thread_local! {
    pub(crate) static STORE_LOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn lock_store() -> std::sync::MutexGuard<'static, Store> {
    #[cfg(test)]
    STORE_LOCKS.set(STORE_LOCKS.get() + 1);
    STORE.lock().unwrap_or_else(|poisoned| {
        let mut store = poisoned.into_inner();
        store.end_worlds_after_panic();
        STORE.clear_poison();
        store
    })
}

fn missing_world(ended_by_panic: &[u64], handle: u64) -> crate::errors::AbiError {
    if ended_by_panic.contains(&handle) {
        "the world ended because a panic interrupted a call that held it".into()
    } else {
        "world handle is stale".into()
    }
}

impl Store {
    /// The lock does not say which world the panicking call was changing, so none can be trusted.
    fn end_worlds_after_panic(&mut self) {
        self.ended_by_panic
            .extend(self.worlds.iter().flatten().map(|entry| entry.handle));
        self.worlds.clear();
        PRESENTATION_REVISIONS.retirements().invalidate_all();
        PRESENTATION_REVISIONS.invalidate_all();
    }

    pub(crate) fn allocate_handle(&mut self) -> Result<u64, AllocationError> {
        let handle = self.next_handle;
        self.next_handle = handle
            .checked_add(1)
            .ok_or(AllocationError::HandleCapacity)?;
        Ok(handle)
    }

    pub fn session(&self, handle: u64) -> Result<&Session, crate::errors::AbiError> {
        self.worlds
            .iter()
            .flatten()
            .find(|entry| entry.handle == handle)
            .map(|entry| &entry.session)
            .ok_or_else(|| missing_world(&self.ended_by_panic, handle))
    }

    pub fn session_mut(&mut self, handle: u64) -> Result<&mut Session, crate::errors::AbiError> {
        self.worlds
            .iter_mut()
            .flatten()
            .find(|entry| entry.handle == handle)
            .map(|entry| &mut entry.session)
            .ok_or_else(|| missing_world(&self.ended_by_panic, handle))
    }
}

impl Session {
    pub fn object(&self, handle: u64) -> Result<ObjectHandle, crate::errors::AbiError> {
        let object = self
            .objects
            .get(&handle)
            .copied()
            .ok_or("object handle is stale or belongs to another world")?;
        if !self.native.object_alive(object) {
            // Building the snapshot only on failure keeps the world's own error for the caller.
            self.native
                .object(object)
                .map_err(crate::errors::AbiError::from)?;
        }
        Ok(object)
    }
    pub(crate) fn mesh_version_candidate(&self) -> Result<u64, &'static str> {
        let version = self.next_mesh_version;
        if !crate::meshes::is_mesh_version_identity(version) {
            return Err("the session exhausted its mesh version identities");
        }
        Ok(version)
    }

    pub(crate) fn advance_mesh_version(&mut self, version: u64) {
        debug_assert_eq!(self.next_mesh_version, version);
        self.next_mesh_version = version + 1;
    }
}

pub(crate) fn create_world(store: &mut Store) -> Result<u64, AllocationError> {
    let mut native = World::new(WorldSettings::default()).map_err(AllocationError::Native)?;
    native.observe_object_retirements(PRESENTATION_REVISIONS.retirements());
    native.observe_presentation_revisions(&PRESENTATION_REVISIONS);
    use worldrunner_world_simulation::{AxisBinding, AxisId, KeyCode};
    let binding = |negative: &[u16], positive: &[u16]| AxisBinding {
        negative: negative.iter().copied().map(KeyCode).collect(),
        positive: positive.iter().copied().map(KeyCode).collect(),
        invert: false,
    };
    native
        .set_input_axes(BTreeMap::from([
            (AxisId(0), binding(&[2, 30], &[5, 31])),
            (AxisId(1), binding(&[20, 29], &[24, 28])),
        ]))
        .map_err(AllocationError::Native)?;
    let handle = store.allocate_handle()?;
    let entry = Some(Entry {
        handle,
        session: Session {
            native,
            presentation: None,
            world_plan: None,
            prepared_stamp: None,
            prepare_profile: None,
            #[cfg(test)]
            full_extractions: 0,
            ui_presentation: None,
            physics_materials: BTreeMap::new(),
            fonts: worldrunner_world_simulation::ui::FontBook::new(Default::default())
                .map_err(|e| AllocationError::Native(e.into()))?,
            font_ids: BTreeMap::new(),
            textures: BTreeMap::new(),
            meshes: BTreeMap::new(),
            mesh_versions: std::collections::BTreeSet::new(),
            next_mesh_version: crate::meshes::FIRST_MESH_VERSION,
            mesh_objects: Vec::new(),
            lights: Vec::new(),
            render_shadows: None,
            faces: Default::default(),
            clones: BTreeMap::new(),
            constructions: BTreeMap::new(),
            dispatch: Default::default(),
            batch_lists: Default::default(),
            objects: crate::object_ids::ObjectIds::default(),
            rect_size_snapshot: Vec::new(),
            pending_commands: Vec::new(),
            draw_block: Default::default(),
            gpu_flush: store.default_gpu_flush,
            flushing: false,
            last_error: None,
        },
    });
    if let Some(slot) = store.worlds.iter_mut().find(|slot| slot.is_none()) {
        *slot = entry;
    } else {
        store.worlds.push(entry);
    }
    Ok(handle)
}

pub(crate) fn destroy_world(store: &mut Store, handle: u64) -> Result<(), crate::errors::AbiError> {
    let entry = store
        .worlds
        .iter_mut()
        .find(|slot| slot.as_ref().is_some_and(|e| e.handle == handle))
        .ok_or_else(|| missing_world(&store.ended_by_panic, handle))?;
    *entry = None;
    PRESENTATION_REVISIONS.retirements().invalidate_all();
    PRESENTATION_REVISIONS.invalidate_all();
    Ok(())
}

pub(crate) fn create_object(store: &mut Store, world: u64) -> Result<u64, AllocationError> {
    store
        .session(world)
        .map_err(|_| AllocationError::InvalidWorld)?;
    let handle = store.allocate_handle()?;
    let session = store
        .session_mut(world)
        .map_err(|_| AllocationError::InvalidWorld)?;
    let object = session
        .native
        .create_object(ObjectDesc::default())
        .map_err(AllocationError::Native)?;
    session.objects.insert(handle, object);
    Ok(handle)
}

pub(crate) fn destroy_object(
    store: &mut Store,
    world: u64,
    object: u64,
) -> Result<(), crate::errors::AbiError> {
    let session = store.session_mut(world)?;
    session
        .native
        .destroy(
            session.object(object)?,
            worldrunner_world_simulation::DestroyWhen::EndOfFrame,
        )
        .map_err(crate::errors::AbiError::from)?;
    session.objects.prune(&session.native);
    Ok(())
}

pub(crate) fn last_error(handle: u64) -> Result<Option<String>, crate::errors::AbiError> {
    let store = lock_store();
    Ok(store.session(handle)?.last_error.clone())
}

/// Observes the same native World owned by the ABI image, without a copied store.
/// The callback holds the global store mutex and must not reenter ABI/store functions.
pub fn with_native_world<T>(
    handle: u64,
    f: impl FnOnce(&World) -> T,
) -> Result<T, crate::errors::AbiError> {
    let store = lock_store();
    Ok(f(&store.session(handle)?.native))
}

pub(crate) fn record_error(store: &mut Store, handle: Option<u64>, message: &str) {
    if let Some(handle) = handle
        && let Ok(session) = store.session_mut(handle)
    {
        session.last_error = Some(message.to_owned());
    }
}

pub fn store_statistics() -> (usize, usize) {
    let store = lock_store();
    (store.worlds.iter().flatten().count(), store.worlds.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_handle_exhaustion_is_checked_before_allocation() {
        let mut store = Store {
            worlds: Vec::new(),
            next_handle: u64::MAX,
            ended_by_panic: Vec::new(),
            default_gpu_flush: None,
        };
        assert!(create_world(&mut store).is_err());
        assert!(store.worlds.is_empty());
        assert_eq!(store.next_handle, u64::MAX);
    }
}
