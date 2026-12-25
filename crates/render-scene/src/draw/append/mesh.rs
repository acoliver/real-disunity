use wgpu::Device;
use worldrunner_render_plan::{MeshHandle, RenderScene, SceneMesh, SkeletonHandle};

use super::{mesh_payload_bytes, mesh_storage, needs_rebuild, require_plain_effects};
use crate::draw::{
    DrawError, ResourceAllocations, SceneGpu, descriptors, prepared, visibility::MeshSelection,
};
use crate::instances::skin::{SkinNeed, skin_needs};

/// A mesh swapped in place.
#[derive(Debug)]
pub struct PreparedMeshReplacement {
    index: usize,
    mesh: prepared::PreparedMesh,
    selection: MeshSelection,
    skeletons: Vec<SkeletonHandle>,
    needs: Vec<SkinNeed>,
    /// The unpack value of each declared level.
    unpacks: Vec<Option<[f32; 4]>>,
}

impl PreparedMeshReplacement {
    /// Prepares `mesh` as the new contents of `handle` in `scene`.
    ///
    /// # Errors
    ///
    /// Returns [`DrawError::NeedsRebuild`] when sky, environment or water effects are present,
    /// because they keep their own copies of mesh buffers, and the preparation errors of a full
    /// upload otherwise.
    pub fn new(
        scene: &RenderScene,
        handle: MeshHandle,
        mesh: &SceneMesh,
    ) -> Result<Self, DrawError> {
        let index = usize::try_from(handle.raw()).expect("u32 table index fits usize");
        require_plain_effects(scene, "mesh", index)?;
        Ok(Self {
            index,
            mesh: prepared::prepare_mesh(index, mesh, scene.geometry().declared_formats())?,
            selection: MeshSelection::new(mesh),
            skeletons: crate::instances::skin::mesh_skeletons(mesh),
            needs: skin_needs(mesh),
            unpacks: mesh
                .lods()
                .iter()
                .map(|lod| lod.declared_vertices())
                .map(|vertices| vertices.map(|vertices| vertices.unpack.unwrap_or([1.0; 4])))
                .collect(),
        })
    }

    /// The device storage the replacement asks for.
    #[must_use]
    pub fn allocations(&self) -> ResourceAllocations {
        ResourceAllocations {
            meshes: mesh_storage(std::slice::from_ref(&self.mesh)),
            ..ResourceAllocations::default()
        }
    }
}

impl SceneGpu {
    /// Checks resident material and skin references before upload or placement validation.
    fn admit_replacement(&self, replacement: &PreparedMeshReplacement) -> Result<(), DrawError> {
        let index = replacement.index;
        let limit = self.resource_base().materials as u64;
        for slot in replacement
            .selection
            .material_slots
            .iter()
            .flatten()
            .flatten()
        {
            slot.validate_material(limit)
                .map_err(|source| DrawError::MeshMaterialReference {
                    mesh: index,
                    source,
                })?;
        }
        let skin = &self.instances.skin;
        let refuse = |source| DrawError::SkinReference {
            mesh: index,
            source,
        };
        skin.admit(&replacement.needs).map_err(refuse)?;
        for (_, object, _) in self
            .instances
            .batches
            .iter()
            .filter(|(key, _)| key.1 == index)
            .flat_map(|(_, batch)| batch.placements())
        {
            descriptors::validate_relief(object, || {
                replacement
                    .selection
                    .has_relief(&self.instances.pipelines, object.material().raw() as usize)
            })?;
            if !replacement.skeletons.is_empty() {
                skin.check_pose(&replacement.skeletons, &object)
                    .map_err(|error| refuse(error.into()))?;
            }
        }
        self.admit_unpacks(replacement)
    }

    /// Refuses a declared level whose unpack value is not the one resident for its slot, because
    /// a replacement writes no slot.
    fn admit_unpacks(&self, replacement: &PreparedMeshReplacement) -> Result<(), DrawError> {
        let index = replacement.index;
        for (level, unpack) in replacement.unpacks.iter().enumerate() {
            let Some(unpack) = unpack else { continue };
            let reason = match self.objects.declared_unpack_slot(index, level) {
                None => "its declared levels need an unpack slot the upload did not make",
                Some((_, resident)) if resident.map(f32::to_bits) != unpack.map(f32::to_bits) => {
                    "its declared unpack value differs from the one written at upload"
                }
                Some(_) => continue,
            };
            return Err(needs_rebuild("mesh", index, reason));
        }
        Ok(())
    }

    /// Uploads the new contents of one mesh. Placements keep drawing it from the same handle.
    ///
    /// Nothing changes when this fails.
    ///
    /// # Errors
    ///
    /// Returns [`DrawError`] for an unknown mesh or level material, a change to the mesh's
    /// skinning mode, an unknown skeleton or joint, or a skin that a live placement cannot drive.
    pub fn replace_mesh_prepared(
        &mut self,
        device: &Device,
        replacement: PreparedMeshReplacement,
    ) -> Result<(), DrawError> {
        let index = replacement.index;
        if index >= self.meshes.len() {
            return Err(needs_rebuild("mesh", index, "it is not resident"));
        }
        if self.instances.skin.is_skinned(index) == replacement.skeletons.is_empty() {
            // Placements batch by mesh, and a skinned mesh's batches carry a skin stream.
            return Err(needs_rebuild(
                "mesh",
                index,
                "its skinning changed, and placements keep skin streams per mesh",
            ));
        }
        self.admit_replacement(&replacement)?;
        let storage = replacement.allocations().merged();
        crate::draw::admission::admit(device, &self.instances.census, &storage)?;
        let bytes = mesh_payload_bytes(&replacement.mesh);
        let uploaded = self
            .arena
            .upload(
                device,
                &self.instances.census,
                std::slice::from_ref(&replacement.mesh),
                |_, level| {
                    self.objects
                        .declared_unpack_slot(index, level)
                        .map(|(offset, _)| offset)
                },
            )?
            .pop()
            .expect("one mesh uploaded");
        self.resource_counters.replace_mesh(index, bytes);
        self.meshes[index] = uploaded;
        self.retained.lent_meshes.get_mut().take();
        self.mesh_selection[index] = replacement.selection;
        self.refresh_blend_summary();
        self.instances
            .skin
            .replace_mesh(index, replacement.skeletons);
        self.instances.forget_mesh_bounds(index);
        self.casters.global();
        Ok(())
    }
}
