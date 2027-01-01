//! Mesh identities recorded by the frame's draws.
use std::collections::BTreeMap;

use super::OffscreenWork;
use crate::World;

/// Draws that still name their original mesh identities.
#[derive(Clone, Debug)]
pub(super) struct MeshVersions {
    live: BTreeMap<u64, Vec<usize>>,
}

impl MeshVersions {
    pub(super) const fn new() -> Self {
        Self {
            live: BTreeMap::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.live.clear();
    }
}

fn mesh_slot(work: &mut OffscreenWork) -> Option<&mut u64> {
    match work {
        OffscreenWork::DrawMesh { mesh, .. }
        | OffscreenWork::DrawMeshIndirect { mesh, .. }
        | OffscreenWork::DrawMeshBatch { mesh, .. }
        | OffscreenWork::DrawSkybox { mesh, .. } => Some(mesh),
        _ => None,
    }
}

impl World {
    /// Whether a draw in this frame still names `id`.
    pub fn has_mesh_draws(&self, id: u64) -> bool {
        self.graphics.mesh_versions.live.contains_key(&id)
    }

    /// Tracks the mesh identity of a draw before the record is appended.
    pub(super) fn note_mesh_draw(&mut self, work: &mut OffscreenWork) {
        if let Some(mesh) = mesh_slot(work).map(|slot| *slot) {
            self.graphics
                .mesh_versions
                .live
                .entry(mesh)
                .or_default()
                .push(self.graphics.offscreen.len());
        }
    }

    /// Redirects draws that still name `id`, returning whether any draw was redirected.
    pub fn freeze_mesh_draws(&mut self, id: u64, version: u64) -> bool {
        let Some(draws) = self.graphics.mesh_versions.live.remove(&id) else {
            return false;
        };
        for index in draws {
            if let Some(slot) = self.graphics.offscreen.get_mut(index).and_then(mesh_slot) {
                *slot = version;
            }
        }
        true
    }
}
