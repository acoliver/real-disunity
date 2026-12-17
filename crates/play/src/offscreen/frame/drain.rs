//! Keys of the invariant parts of a drain. The snapshot and available assets cannot change here.

use rustc_hash::FxHashMap;
use std::sync::Arc;

use worldrunner_render_program::ids::{MaterialId, MeshId};
use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{
    MaterialId as WorldMaterialId, RendererMesh, RendererView,
};

use super::materials::Binding;
use super::{Available, Mapper, RendererSkip, Skip};
use crate::offscreen::ids;

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) enum MeshSource {
    Asset(u64),
    Generated(ComponentHandle),
}

impl MeshSource {
    pub(super) fn of(view: &RendererView) -> Self {
        match view.mesh {
            RendererMesh::Asset(id) => Self::Asset(id),
            RendererMesh::Generated { component, .. } => Self::Generated(component),
        }
    }

    pub(super) fn identity(self, available: &Available) -> Option<u64> {
        match self {
            Self::Asset(mesh) => ids::asset_mesh_id(mesh),
            Self::Generated(component) => available.generated_meshes.get(&component).copied(),
        }
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) struct Slots<'a> {
    pub(super) mesh: MeshId,
    pub(super) materials: &'a [Option<WorldMaterialId>],
    pub(super) queue: Option<i32>,
}

#[derive(Default)]
pub(super) struct Drain<'a> {
    meshes: FxHashMap<MeshSource, Option<MeshId>>,
    pub(super) slots: FxHashMap<Slots<'a>, Result<Arc<Vec<MaterialId>>, RendererSkip>>,
    pub(super) materials: FxHashMap<(WorldMaterialId, Option<i32>), Result<Binding<'a>, Skip>>,
}

impl Mapper<'_> {
    pub(in crate::offscreen) fn renderer_mesh(&mut self, view: &RendererView) -> Option<MeshId> {
        let source = MeshSource::of(view);
        let cache = self.storage.cache_drain();
        if cache && let Some(&mesh) = self.drain.meshes.get(&source) {
            return mesh;
        }
        #[cfg(test)]
        {
            self.report.mesh_resolutions += 1;
        }
        let mesh = source
            .identity(self.available)
            .filter(|id| self.available.meshes.contains(id))
            .map(ids::mesh);
        if cache {
            self.drain.meshes.insert(source, mesh);
        }
        mesh
    }
}
