//! Registering the meshes a snapshot names: reading what the engine stored a new generation of,
//! uploading it, and keeping the adapter's record of it in step with what the state holds.

use std::collections::{BTreeMap, BTreeSet};

use worldrunner_disunity_runtime::MeshChannels;
use worldrunner_render_program::unity::offscreen::OffscreenError;

use super::super::assets::{Assets, MeshError, mesh_of};
use super::super::bounds::Bounds;
use super::super::frame::{Available, Report};
use super::super::ids;
use super::super::ui_mesh::{generated_channels, generated_generation};
use super::{Gpu, OffscreenAdapter, Settling, Stored};
use worldrunner_world_simulation::ComponentHandle;
use worldrunner_world_simulation::graphics::{
    GeneratedColour, GraphicsSnapshot, RendererMesh, UiGeometry,
};

#[cfg(test)]
#[path = "mesh_residency_tests.rs"]
mod mesh_residency_tests;

pub(super) struct GeneratedIds {
    by_component: BTreeMap<ComponentHandle, u64>,
    by_identity: BTreeMap<u64, ComponentHandle>,
    next: u64,
}

impl Default for GeneratedIds {
    fn default() -> Self {
        Self {
            by_component: BTreeMap::new(),
            by_identity: BTreeMap::new(),
            next: ids::GENERATED_MESH_START,
        }
    }
}

impl GeneratedIds {
    fn get_or_assign(&mut self, component: ComponentHandle) -> Option<u64> {
        use std::collections::btree_map::Entry;
        match self.by_component.entry(component) {
            Entry::Occupied(held) => Some(*held.get()),
            Entry::Vacant(slot) => {
                let identity = ids::generated_mesh_id(self.next)?;
                self.next = identity.checked_add(1)?;
                self.by_identity.insert(identity, component);
                Some(*slot.insert(identity))
            }
        }
    }

    pub(super) fn retire(&mut self, identity: u64) {
        if let Some(component) = self.by_identity.remove(&identity) {
            self.by_component.remove(&component);
        }
    }
}

#[derive(Clone, Copy)]
struct GeneratedSource<'a> {
    geometry: &'a UiGeometry,
    tint: [f32; 4],
    colour: GeneratedColour,
}

pub(super) struct NamedMeshes<'a> {
    pub(super) ids: BTreeSet<u64>,
    generated: BTreeMap<u64, GeneratedSource<'a>>,
}

/// What uploading a mesh the engine stored came to.
enum MeshUpload {
    /// It is in the state, with the box of its vertices and the index count of each sub-mesh.
    Held {
        bounds: Option<Bounds>,
        sub_meshes: Vec<u32>,
    },
    /// It has no vertices or no sub-mesh with an index, which is not a failure.
    NothingToDraw,
    /// It is wrong, and stays wrong until the engine stores a new generation of it.
    Malformed,
    /// The device or the budget refused it. Nothing says it would be refused again.
    Refused,
}

impl OffscreenAdapter {
    pub(super) fn named_meshes<'a>(
        &mut self,
        snapshot: &'a GraphicsSnapshot,
        draw_meshes: &[u64],
        available: &mut Available,
        notes: &mut Report,
    ) -> NamedMeshes<'a> {
        let mut named = NamedMeshes {
            ids: BTreeSet::new(),
            generated: BTreeMap::new(),
        };
        for renderer in &snapshot.renderers {
            match &renderer.mesh {
                RendererMesh::Asset(mesh) => named.add_asset(*mesh, notes),
                RendererMesh::Generated {
                    component,
                    geometry,
                    tint,
                    colour,
                    ..
                } => {
                    if let Some(identity) = self.generated_ids.get_or_assign(*component) {
                        available.generated_meshes.insert(*component, identity);
                        named.ids.insert(identity);
                        named.generated.insert(
                            identity,
                            GeneratedSource {
                                geometry,
                                tint: *tint,
                                colour: *colour,
                            },
                        );
                    } else {
                        notes.count("mesh:GeneratedIdExhausted");
                    }
                }
            }
        }
        for mesh in draw_meshes {
            named.add_asset(*mesh, notes);
        }
        named
    }

    /// Reads, uploads and records each mesh of `identities` the engine has a new generation of.
    pub(super) fn register_meshes(
        &mut self,
        named: NamedMeshes<'_>,
        assets: &dyn Assets,
        gpu: &mut Gpu<'_>,
        notes: &mut Report,
        settling: Settling,
    ) {
        for identity in named.ids {
            let known = self
                .residency
                .meshes
                .get(&identity)
                .map_or(0, |held| held.stored.generation);
            let generated = named.generated.get(&identity);
            let stored = if let Some(source) = generated {
                match source.changed_mesh(known) {
                    Ok(stored) => stored,
                    Err(error) => {
                        notes.fail("mesh", None, &error);
                        let generation =
                            generated_generation(source.geometry, source.tint, source.colour);
                        self.note_mesh(identity, generation, MeshUpload::Malformed, gpu);
                        continue;
                    }
                }
            } else {
                let Ok(stored) = assets.mesh(identity, known) else {
                    notes.count("mesh:Read");
                    continue;
                };
                stored
            };
            let Some(stored) = stored else { continue };
            let upload = self.upload_mesh(identity, &stored, gpu, notes, settling);
            if matches!(upload, MeshUpload::Held { .. }) {
                if generated.is_some() {
                    notes.note_many("generated mesh uploads", 1);
                }
                if let Some(bytes) = self.residency.evicted_meshes.take(identity) {
                    notes.reclaimed.reuploaded_meshes += 1;
                    notes.reclaimed.reuploaded_bytes += bytes;
                }
            }
            self.note_mesh(identity, stored.generation, upload, gpu);
        }
    }

    /// Uploads a mesh the engine stored a new generation of, in place of the one held.
    fn upload_mesh(
        &mut self,
        identity: u64,
        stored: &MeshChannels,
        gpu: &mut Gpu<'_>,
        notes: &mut Report,
        settling: Settling,
    ) -> MeshUpload {
        let mesh = match mesh_of(stored) {
            Ok(mesh) => mesh,
            Err(MeshError::Empty(empty)) => {
                // Nothing to draw is not a failure. The mesh stays unusable, so renderers of it
                // are skipped and a mesh draw of it is refused as empty.
                *notes
                    .census
                    .entry(format!("mesh with nothing to draw: {empty}"))
                    .or_default() += 1;
                return MeshUpload::NothingToDraw;
            }
            Err(error) => {
                notes.fail("mesh", None, &error);
                return MeshUpload::Malformed;
            }
        };
        let uploaded = self.with_room(gpu.state, gpu.runtime, notes, settling, |state, runtime| {
            state.set_mesh(runtime, ids::mesh(identity), &mesh)
        });
        match uploaded {
            Ok(()) => MeshUpload::Held {
                bounds: Bounds::of_mesh(&mesh),
                sub_meshes: mesh.sub_meshes.iter().map(|sub| sub.count).collect(),
            },
            // The state found the mesh itself wrong; the engine's mesh is the same until its
            // generation rises.
            Err(error @ OffscreenError::BadMesh { .. }) => {
                notes.fail("mesh", None, &error);
                MeshUpload::Malformed
            }
            // The device or the budget refused it, which a later snapshot may find otherwise.
            Err(error) => {
                notes.fail("mesh", None, &error);
                MeshUpload::Refused
            }
        }
    }

    /// Keeps what an upload came to. The state holds the mesh exactly when the adapter's entry is
    /// usable: any other outcome gives back the storage of the mesh that was held and its
    /// metadata, so a replacement that failed leaves no old geometry behind.
    fn note_mesh(&mut self, identity: u64, generation: u64, upload: MeshUpload, gpu: &mut Gpu<'_>) {
        let (usable, empty, bounds, sub_meshes) = match upload {
            MeshUpload::Held { bounds, sub_meshes } => (true, false, bounds, sub_meshes),
            MeshUpload::NothingToDraw | MeshUpload::Malformed | MeshUpload::Refused => {
                gpu.state.release_mesh(gpu.runtime, ids::mesh(identity));
                if matches!(upload, MeshUpload::Refused) {
                    // Without the generation, the engine gives the whole mesh again next time.
                    self.forget_mesh(identity);
                    return;
                }
                let empty = matches!(upload, MeshUpload::NothingToDraw);
                (false, empty, None, Vec::new())
            }
        };
        self.residency.store_mesh(
            identity,
            Stored {
                generation,
                sampler_generation: 0,
                usable,
                empty,
                last_named: self.epoch,
            },
            bounds,
            sub_meshes,
        );
    }

    /// Forgets a mesh after its GPU storage is released or its upload is refused.
    pub(super) fn forget_mesh(&mut self, identity: u64) {
        self.residency.forget_mesh(identity);
        self.generated_ids.retire(identity);
    }
}

impl NamedMeshes<'_> {
    fn add_asset(&mut self, mesh: u64, notes: &mut Report) {
        if let Some(mesh) = ids::asset_mesh_id(mesh) {
            self.ids.insert(mesh);
        } else {
            notes.count("mesh:ReservedCanvasId");
        }
    }
}

impl GeneratedSource<'_> {
    fn changed_mesh(self, known: u64) -> Result<Option<MeshChannels>, String> {
        let generation = generated_generation(self.geometry, self.tint, self.colour);
        (generation != known)
            .then(|| generated_channels(self.geometry, self.tint, self.colour, generation))
            .transpose()
    }
}
