//! Budget reservations of a resident scene's textures and meshes, held so that replacing one
//! releases its storage without retiring the scene.
use std::sync::Arc;

use worldrunner_render_gpu::configuration::{AllocationReservation, AllocationSet};
use worldrunner_render_plan::{MeshHandle, TextureHandle};

use super::SceneGpu;
use super::resources::table_index;

/// The storage one upload asks for, divided by what releases it.
#[derive(Clone, Debug, Default)]
pub struct ResourceAllocations {
    /// One set for each texture, in table order.
    pub(super) textures: Vec<AllocationSet>,
    /// Every mesh of the upload. They are packed into shared buffers, which the device frees
    /// when the last mesh that reads them goes.
    pub(super) meshes: AllocationSet,
    /// What lives as long as the resident scene.
    pub(super) scene: AllocationSet,
}

impl ResourceAllocations {
    /// The whole upload as one set.
    #[must_use]
    pub fn merged(self) -> AllocationSet {
        let mut all = self.scene;
        all.extend(self.meshes);
        for texture in self.textures {
            all.extend(texture);
        }
        all
    }

    pub(crate) fn into_sets(self) -> Vec<AllocationSet> {
        let mut sets = vec![self.scene, self.meshes];
        sets.extend(self.textures);
        sets
    }
}

/// The admitted storage of one [`ResourceAllocations`].
#[derive(Debug)]
pub struct ResourceReservations {
    textures: Vec<Arc<AllocationReservation>>,
    meshes: Arc<AllocationReservation>,
    scene: Arc<AllocationReservation>,
}

impl ResourceReservations {
    /// `admitted` holds one reservation for each of [`ResourceAllocations::into_sets`], in order.
    pub(crate) fn new(admitted: Vec<AllocationReservation>) -> Self {
        let mut admitted = admitted.into_iter().map(Arc::new);
        let scene = admitted.next().expect("scene reservation");
        let meshes = admitted.next().expect("mesh reservation");
        Self {
            textures: admitted.collect(),
            meshes,
            scene,
        }
    }

    /// Every reservation, for an owner that releases them together.
    #[must_use]
    pub fn into_all(self) -> Vec<Arc<AllocationReservation>> {
        let mut all = self.textures;
        all.extend([self.meshes, self.scene]);
        all
    }
}

/// The reservations a resident scene holds. An entry is `None` for a resource uploaded without
/// a budget.
#[derive(Debug)]
pub(super) struct ResidentReservations {
    /// Held only, until the resident retires.
    _scene: Option<Arc<AllocationReservation>>,
    textures: Vec<Option<Arc<AllocationReservation>>>,
    /// Meshes uploaded together hold the same reservation.
    meshes: Vec<Option<Arc<AllocationReservation>>>,
}

impl ResidentReservations {
    pub(super) fn new(textures: usize, meshes: usize) -> Self {
        Self {
            _scene: None,
            textures: vec![None; textures],
            meshes: vec![None; meshes],
        }
    }
}

impl SceneGpu {
    /// Keeps the storage the scene was uploaded with admitted: each texture until it is
    /// replaced, the meshes until all of them are, and the rest until this resident retires.
    pub fn retain_resource_reservation(&mut self, admitted: ResourceReservations) {
        let held = &mut self.resource_counters.reservations;
        *held = ResidentReservations {
            _scene: Some(admitted.scene),
            textures: admitted.textures.into_iter().map(Some).collect(),
            meshes: vec![Some(admitted.meshes); held.meshes.len()],
        };
    }

    /// Keeps the storage of the resources the last append added admitted.
    pub fn retain_append_reservation(&mut self, admitted: ResourceReservations) {
        let meshes = self.meshes.len();
        let held = &mut self.resource_counters.reservations;
        held.textures
            .extend(admitted.textures.into_iter().map(Some));
        held.meshes.resize(meshes, Some(admitted.meshes));
    }

    /// Keeps the storage of a texture's new contents admitted and returns the reservation of
    /// the old ones, which the caller holds until the device has finished with them.
    #[must_use]
    pub fn exchange_texture_reservation(
        &mut self,
        handle: TextureHandle,
        admitted: ResourceReservations,
    ) -> Option<Arc<AllocationReservation>> {
        let next = admitted.textures.into_iter().next();
        let held = &mut self.resource_counters.reservations.textures;
        std::mem::replace(&mut held[table_index(handle)], next)
    }

    /// Keeps the storage of a mesh's new contents admitted and returns the reservation the old
    /// ones shared with the meshes uploaded beside them.
    #[must_use]
    pub fn exchange_mesh_reservation(
        &mut self,
        handle: MeshHandle,
        admitted: ResourceReservations,
    ) -> Option<Arc<AllocationReservation>> {
        let index = usize::try_from(handle.raw()).expect("u32 table index fits usize");
        let held = &mut self.resource_counters.reservations.meshes;
        held[index].replace(admitted.meshes)
    }
}
