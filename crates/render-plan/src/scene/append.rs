//! Growing and patching the resource tables of a scene in place.
//!
//! Appending checks the new entries against the combined tables, so its cost follows the size
//! of the addition. The result equals the scene built from the combined tables in one step.
use super::{
    MeshHandle, RenderScene, SceneMaterial, SceneMesh, SceneTexture, SceneValidationError,
    TextureHandle, require_handle, table_limit,
};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Textures, materials and meshes to add after the ones a scene holds. The new entries take the
/// next handles in each table, in order, and may refer to old and new entries alike.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneAppend {
    pub textures: Vec<SceneTexture>,
    pub materials: Vec<SceneMaterial>,
    pub meshes: Vec<SceneMesh>,
}

impl SceneAppend {
    /// Whether there is nothing to add.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty() && self.materials.is_empty() && self.meshes.is_empty()
    }
}

/// New contents for textures and meshes a scene already holds, applied together. No handle may
/// appear twice in one table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneReplacements {
    pub textures: Vec<(TextureHandle, SceneTexture)>,
    pub meshes: Vec<(MeshHandle, SceneMesh)>,
}

impl SceneReplacements {
    /// Checks that every replacement handle addresses its table and appears once.
    ///
    /// # Errors
    ///
    /// Returns the first out-of-range or duplicate handle.
    pub fn validate_handles(&self, scene: &RenderScene) -> Result<(), SceneValidationError> {
        require_distinct(
            "texture replacement",
            "texture",
            self.textures.iter().map(|(handle, _)| handle.raw()),
            table_limit(scene.resources().textures().len(), "textures")?,
        )?;
        require_distinct(
            "mesh replacement",
            "mesh",
            self.meshes.iter().map(|(handle, _)| handle.raw()),
            table_limit(scene.geometry().meshes().len(), "meshes")?,
        )
    }

    /// Whether there is nothing to replace.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty() && self.meshes.is_empty()
    }
}

impl RenderScene {
    /// Adds the entries of `append` after the existing ones. Existing objects, terrain,
    /// decals and effects keep their meaning because no handle moves.
    ///
    /// The tables are shared copy-on-write, so the first append to a scene whose tables
    /// another scene still shares copies them once.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] for an invalid entry, a handle outside the combined
    /// tables, or a declared vertex format that does not match the packed mesh. The scene is
    /// unchanged.
    pub fn append_resources(&mut self, append: SceneAppend) -> Result<(), SceneValidationError> {
        let SceneAppend {
            textures,
            materials,
            meshes,
        } = append;
        let named = |offset: usize, source| SceneValidationError::AppendedEntry {
            table: "mesh",
            index: self.geometry.meshes.len() + offset,
            source: Box::new(source),
        };
        for (offset, mesh) in meshes.iter().enumerate() {
            mesh.validate()
                .and_then(|()| self.geometry.validate_declared_mesh(mesh))
                .and_then(|()| self.geometry.validate_mesh_skinning(mesh))
                .map_err(|error| named(offset, error))?;
        }
        let meshes_before = self.geometry.meshes.len();
        if u32::try_from(meshes_before + meshes.len()).is_err() {
            return Err(SceneValidationError::ArithmeticOverflow { part: "mesh table" });
        }
        let limit = table_limit(
            self.resources.materials().len() + materials.len(),
            "materials",
        )?;
        for (offset, mesh) in meshes.iter().enumerate() {
            mesh_materials(mesh, limit).map_err(|error| named(offset, error))?;
        }
        self.resources.append(textures, materials)?;
        if !meshes.is_empty() {
            Arc::make_mut(&mut self.geometry.meshes).extend(meshes);
        }
        Ok(())
    }

    /// Replaces one texture. Every handle keeps its meaning.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] when `handle` is outside the table, the texture is
    /// invalid, or a material, effect or terrain layer can no longer use it. The scene is
    /// unchanged.
    pub fn replace_texture(
        &mut self,
        handle: TextureHandle,
        texture: SceneTexture,
    ) -> Result<(), SceneValidationError> {
        self.replace_resources(SceneReplacements {
            textures: vec![(handle, texture)],
            meshes: Vec::new(),
        })
    }

    /// Replaces one mesh. Every handle keeps its meaning.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] when `handle` is outside the table, the mesh is
    /// invalid, a declared vertex format does not match the packed mesh, or a level material
    /// slot names a material outside the table. The scene is unchanged.
    pub fn replace_mesh(
        &mut self,
        handle: MeshHandle,
        mesh: SceneMesh,
    ) -> Result<(), SceneValidationError> {
        self.replace_resources(SceneReplacements {
            textures: Vec::new(),
            meshes: vec![(handle, mesh)],
        })
    }

    /// Replaces every named texture and mesh together. Every handle keeps its meaning.
    ///
    /// Only the resulting scene has to be valid, so the entries may depend on each other and
    /// their order does not matter.
    ///
    /// # Errors
    ///
    /// Returns [`SceneValidationError`] when a handle is outside its table or named twice, a
    /// replacement is invalid, or the rest of the scene can no longer use one. The scene is
    /// unchanged.
    pub fn replace_resources(
        &mut self,
        replacements: SceneReplacements,
    ) -> Result<(), SceneValidationError> {
        replacements.validate_handles(self)?;
        let SceneReplacements {
            mut textures,
            mut meshes,
        } = replacements;
        let materials = table_limit(self.resources.materials().len(), "materials")?;
        for (_, mesh) in &meshes {
            mesh.validate()?;
            self.geometry.validate_declared_mesh(mesh)?;
            mesh_materials(mesh, materials)?;
            self.geometry.validate_mesh_skinning(mesh)?;
        }
        // Edited in place: a proposed copy of the scene would copy every texture's bytes.
        self.resources.replace_textures(&mut textures)?;
        self.swap_meshes(&mut meshes);
        let result = self.validate_replaced(!meshes.is_empty());
        if result.is_err() {
            self.swap_meshes(&mut meshes);
            self.resources
                .replace_textures(&mut textures)
                .expect("the replaced textures were valid");
        }
        result
    }

    /// Exchanges each named mesh with the one in the table. A second call undoes the first.
    fn swap_meshes(&mut self, meshes: &mut [(MeshHandle, SceneMesh)]) {
        if meshes.is_empty() {
            return;
        }
        let table = Arc::make_mut(&mut self.geometry.meshes);
        for (handle, mesh) in meshes {
            let index = usize::try_from(handle.raw()).expect("u32 table index fits usize");
            std::mem::swap(&mut table[index], mesh);
        }
    }

    /// Checks what the objects ask of replaced textures and meshes.
    fn validate_replaced(&self, meshes: bool) -> Result<(), SceneValidationError> {
        if meshes {
            // A replacement can gain or lose a skeleton, so the objects drawing it need rechecking.
            self.geometry.validate_objects()?;
        }
        self.validate_mesh_scalar_channels()
    }
}

/// Requires every handle of a batch to address its table, and none to appear twice.
fn require_distinct(
    part: &'static str,
    resource: &'static str,
    handles: impl Iterator<Item = u32>,
    limit: u64,
) -> Result<(), SceneValidationError> {
    let mut seen = BTreeSet::new();
    for handle in handles {
        require_handle(part, handle, resource, limit)?;
        if !seen.insert(handle) {
            return Err(SceneValidationError::DuplicateReplacement { resource, handle });
        }
    }
    Ok(())
}

/// Requires every level material slot of `mesh` to address a material table of `limit` entries.
fn mesh_materials(mesh: &SceneMesh, limit: u64) -> Result<(), SceneValidationError> {
    for slot in mesh
        .lods()
        .iter()
        .flat_map(|lod| lod.material_slots().into_iter().flatten())
    {
        slot.validate_material(limit)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "append_declared_tests.rs"]
mod declared_tests;
#[cfg(test)]
#[path = "append_declared_valid_tests.rs"]
mod declared_valid_tests;
#[cfg(test)]
#[path = "append_tests.rs"]
mod tests;
