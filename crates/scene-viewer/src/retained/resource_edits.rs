//! Resource edits that change the resident scene in place: appended items and replaced
//! textures and meshes.
//!
//! The host validates and prepares an edit when it is accepted, changes its own scene at once
//! so later object edits see the new handles, and queues the prepared bytes for the renderer,
//! which admits and uploads only those bytes when the edit becomes the front generation.
use super::{RetainedHost, RetainedUpdate};
use crate::ViewerError;
use std::collections::BTreeSet;
use worldrunner_render_gpu::configuration::AllocationSet;
use worldrunner_render_plan::{SceneAlphaMode, SceneAppend, SceneEffects, SceneReplacements};
use worldrunner_render_scene::draw::{
    PreparedAppend, PreparedReplacements, ResourceAllocations, ResourceBase,
};

/// The upload form of one accepted resource edit.
#[derive(Debug)]
pub(crate) enum PreparedEdit {
    Append(PreparedAppend),
    Replace(PreparedReplacements),
}

impl PreparedEdit {
    /// The device storage the edit asks for, admitted before it uploads.
    pub(crate) fn allocations(&self) -> ResourceAllocations {
        match self {
            Self::Append(edit) => edit.allocations(),
            Self::Replace(edit) => edit.allocations(),
        }
    }

    /// The complete census request, including buffers uploaded outside scheduler admission.
    pub(crate) fn census_allocations(&self) -> AllocationSet {
        match self {
            Self::Append(edit) => edit.upload_allocations(),
            Self::Replace(edit) => edit.allocations().merged(),
        }
    }

    /// The device features the edit needs for its upload.
    #[must_use]
    pub(crate) fn required_features(&self) -> wgpu::Features {
        match self {
            Self::Append(edit) => edit.required_features(),
            Self::Replace(edit) => edit.required_features(),
        }
    }
}

pub(super) fn is_resource_edit(update: &RetainedUpdate) -> bool {
    matches!(
        update,
        RetainedUpdate::AppendResources(_)
            | RetainedUpdate::ReplaceTexture { .. }
            | RetainedUpdate::ReplaceMesh { .. }
            | RetainedUpdate::ReplaceResources(_)
    )
}

/// Turns a single replacement into a batch of one, so that both take the same path.
fn batched(update: RetainedUpdate) -> RetainedUpdate {
    let replacements = match update {
        RetainedUpdate::ReplaceTexture { handle, texture } => SceneReplacements {
            textures: vec![(handle, texture)],
            ..SceneReplacements::default()
        },
        RetainedUpdate::ReplaceMesh { handle, mesh } => SceneReplacements {
            meshes: vec![(handle, mesh)],
            ..SceneReplacements::default()
        },
        other => return other,
    };
    RetainedUpdate::ReplaceResources(replacements)
}

/// Whether the edit names no resource at all, and whether it names a texture.
fn extent(update: &RetainedUpdate) -> (bool, bool) {
    match update {
        RetainedUpdate::AppendResources(append) => (append.is_empty(), !append.textures.is_empty()),
        RetainedUpdate::ReplaceResources(batch) => (batch.is_empty(), !batch.textures.is_empty()),
        _ => unreachable!("only resource edits have an extent"),
    }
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
        let update = batched(update);
        let (empty, textures) = extent(&update);
        if empty {
            return Ok(());
        }
        let rebuild = self.options.texture_tiers.is_some() && textures;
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
            RetainedUpdate::ReplaceResources(replacements) => {
                PreparedEdit::Replace(PreparedReplacements::new(scene, replacements)?)
            }
            _ => unreachable!("only resource edits are prepared"),
        })
    }

    /// Changes the host's scene, which stays what a full replacement would build, and returns
    /// the update to queue. The scene takes the appended meshes and all replacements without a
    /// copy: beside the prepared edit, the renderer needs only the textures and materials of a
    /// queued append, for decals.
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
            RetainedUpdate::ReplaceResources(replacements) => {
                self.replace_resources(replacements)?;
                Ok(RetainedUpdate::ReplaceResources(
                    SceneReplacements::default(),
                ))
            }
            _ => unreachable!("only resource edits change resources"),
        }
    }

    /// Changes the host's scene, or leaves it alone when a replaced mesh would give an object
    /// blended draws that the scene's effects have no pass for.
    fn replace_resources(&mut self, replacements: SceneReplacements) -> Result<(), ViewerError> {
        let scene = self.scene.as_mut().expect("scene resolved before edits");
        let may_need_mesh_alpha = !replacements.meshes.is_empty()
            && !scene.effects().is_some_and(SceneEffects::mesh_alpha)
            && scene
                .resources()
                .materials()
                .iter()
                .any(|material| matches!(material.alpha_mode(), SceneAlphaMode::Blend(_)));
        if !may_need_mesh_alpha {
            return scene
                .replace_resources(replacements)
                .map_err(|error| invalid(&error));
        }
        let replaced: BTreeSet<u32> = replacements
            .meshes
            .iter()
            .map(|(handle, _)| handle.raw())
            .collect();
        let mut proposed = scene.clone();
        proposed
            .replace_resources(replacements)
            .map_err(|error| invalid(&error))?;
        crate::scene_content::validate_mesh_alpha(
            &proposed,
            proposed.effects(),
            self.objects
                .values()
                .copied()
                .filter(|object| replaced.contains(&object.mesh().raw())),
        )?;
        *scene = proposed;
        Ok(())
    }
}

#[cfg(test)]
#[path = "resource_edits_tests.rs"]
pub(crate) mod tests;
