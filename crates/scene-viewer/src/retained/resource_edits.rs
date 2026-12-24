//! Resource edits that change the resident scene in place: appended items and replaced
//! textures and meshes.
//!
//! The host validates and prepares an edit when it is accepted, changes its own scene at once
//! so later object edits see the new handles, and queues the prepared bytes for the renderer,
//! which admits and uploads only those bytes when the edit becomes the front generation.
use super::{RetainedHost, RetainedUpdate};
use crate::ViewerError;
use worldrunner_render_gpu::configuration::AllocationSet;
use worldrunner_render_plan::{SceneAlphaMode, SceneAppend, SceneEffects};
use worldrunner_render_scene::draw::{
    PreparedAppend, PreparedMeshReplacement, PreparedTextureReplacement, ResourceBase,
};

/// The upload form of one accepted resource edit.
#[derive(Debug)]
pub(crate) enum PreparedEdit {
    Append(PreparedAppend),
    Texture(PreparedTextureReplacement),
    Mesh(PreparedMeshReplacement),
}

impl PreparedEdit {
    /// The device storage the edit asks for, admitted before it uploads.
    pub(crate) fn allocations(&self) -> AllocationSet {
        match self {
            Self::Append(edit) => edit.allocations(),
            Self::Texture(edit) => edit.allocations(),
            Self::Mesh(edit) => edit.allocations(),
        }
    }

    /// The device features the prepared textures need.
    pub(crate) fn required_features(&self) -> wgpu::Features {
        match self {
            Self::Append(edit) => edit.required_features(),
            Self::Texture(edit) => edit.required_features(),
            Self::Mesh(_) => wgpu::Features::empty(),
        }
    }
}

pub(super) fn is_resource_edit(update: &RetainedUpdate) -> bool {
    matches!(
        update,
        RetainedUpdate::AppendResources(_)
            | RetainedUpdate::ReplaceTexture { .. }
            | RetainedUpdate::ReplaceMesh { .. }
    )
}

fn invalid(error: &worldrunner_render_plan::SceneValidationError) -> ViewerError {
    ViewerError::Driver(error.to_string())
}

impl RetainedHost {
    /// Accepts an in-place resource edit, or fails before changing anything.
    pub(super) fn apply_resource_edit(
        &mut self,
        update: RetainedUpdate,
    ) -> Result<(), ViewerError> {
        if matches!(&update, RetainedUpdate::AppendResources(append) if append.is_empty()) {
            return Ok(());
        }
        let rebuild = self.options.texture_tiers.is_some()
            && match &update {
                RetainedUpdate::ReplaceTexture { .. } => true,
                RetainedUpdate::AppendResources(append) => !append.textures.is_empty(),
                _ => false,
            };
        if rebuild {
            self.materialize_objects()?;
        }
        let edit = self.prepare_edit(&update)?;
        let update = self.edit_resources(update)?;
        self.enqueue(update, rebuild);
        if rebuild {
            return Ok(());
        }
        let preparation = self
            .staged_preparations
            .back_mut()
            .ok_or_else(|| ViewerError::Driver("accepted edit was not staged".into()))?;
        preparation.edit = Some(edit);
        Ok(())
    }

    /// Prepares only the bytes the edit changes, which also refuses what needs a rebuild.
    fn prepare_edit(&self, update: &RetainedUpdate) -> Result<PreparedEdit, ViewerError> {
        let scene = self.scene();
        Ok(match update {
            RetainedUpdate::AppendResources(append) => {
                let base = ResourceBase {
                    textures: scene.resources().textures().len(),
                    materials: scene.resources().materials().len(),
                    meshes: scene.geometry().meshes().len(),
                };
                PreparedEdit::Append(PreparedAppend::new(base, append)?)
            }
            RetainedUpdate::ReplaceTexture { handle, texture } => {
                PreparedEdit::Texture(PreparedTextureReplacement::new(scene, *handle, texture)?)
            }
            RetainedUpdate::ReplaceMesh { handle, mesh } => {
                PreparedEdit::Mesh(PreparedMeshReplacement::new(scene, *handle, mesh)?)
            }
            _ => unreachable!("only resource edits are prepared"),
        })
    }

    /// Changes the host's scene, which stays what a full replacement would build, and returns
    /// the update to queue. The scene takes the appended meshes without a copy: the renderer
    /// needs only the textures and materials of the queued append, for decals.
    fn edit_resources(&mut self, update: RetainedUpdate) -> Result<RetainedUpdate, ViewerError> {
        let scene = self
            .scene
            .as_mut()
            .ok_or_else(|| ViewerError::Driver("scene must be resolved before edits".into()))?;
        match update {
            RetainedUpdate::AppendResources(append) => {
                let SceneAppend {
                    textures,
                    materials,
                    meshes,
                } = append;
                scene
                    .append_resources(SceneAppend {
                        textures: textures.clone(),
                        materials: materials.clone(),
                        meshes,
                    })
                    .map_err(|error| invalid(&error))?;
                Ok(RetainedUpdate::AppendResources(SceneAppend {
                    textures,
                    materials,
                    meshes: Vec::new(),
                }))
            }
            RetainedUpdate::ReplaceTexture { handle, texture } => {
                scene
                    .replace_texture(handle, texture.clone())
                    .map_err(|error| invalid(&error))?;
                Ok(RetainedUpdate::ReplaceTexture { handle, texture })
            }
            RetainedUpdate::ReplaceMesh { handle, mesh } => {
                if scene.effects().is_some_and(SceneEffects::mesh_alpha)
                    || !scene
                        .resources()
                        .materials()
                        .iter()
                        .any(|material| matches!(material.alpha_mode(), SceneAlphaMode::Blend(_)))
                {
                    scene
                        .replace_mesh(handle, mesh.clone())
                        .map_err(|error| invalid(&error))?;
                    return Ok(RetainedUpdate::ReplaceMesh { handle, mesh });
                }
                let mut proposed = scene.clone();
                proposed
                    .replace_mesh(handle, mesh.clone())
                    .map_err(|error| invalid(&error))?;
                crate::scene_content::validate_mesh_alpha(
                    &proposed,
                    proposed.effects(),
                    self.objects
                        .values()
                        .copied()
                        .filter(|object| object.mesh() == handle),
                )?;
                *scene = proposed;
                Ok(RetainedUpdate::ReplaceMesh { handle, mesh })
            }
            _ => unreachable!("only resource edits change resources"),
        }
    }
}

#[cfg(test)]
#[path = "resource_edits_tests.rs"]
pub(crate) mod tests;
