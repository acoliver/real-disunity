//! Publishes an accepted resource edit: admits its bytes, then uploads only those bytes.
use super::{GpuContext, Presentation, Resident};
use crate::retained::resource_edits::PreparedEdit;
use crate::{RetainedUpdate, ViewerError};
use worldrunner_render_scene::draw::SceneGpu;
use worldrunner_render_scene::renderer::ScenePipelines;

impl Resident {
    /// The resident scene with the pipelines its material bind groups are built against.
    fn scene_and_pipelines_mut(&mut self) -> (&mut SceneGpu, &ScenePipelines) {
        match self {
            Self::Plain(plain) => (&mut plain.gpu, &plain.pipelines),
            Self::Shadowed(shadowed) => shadowed.scene_and_pipelines_mut(),
        }
    }
}

fn admit(
    context: &GpuContext,
    presentation: &mut Presentation,
    edit: &PreparedEdit,
) -> Result<worldrunner_render_gpu::configuration::AllocationReservation, ViewerError> {
    if !context
        .device()
        .features()
        .contains(edit.required_features())
    {
        return Err(ViewerError::UnsupportedScene(
            "streamed textures require unavailable device features",
        ));
    }
    Ok(presentation
        .scheduler
        .reserve(context, edit.allocations(), None)?)
}

/// Reserves the edit's storage against the presentation budget before uploading it.
pub(super) fn publish(
    context: &GpuContext,
    resident: &mut Resident,
    presentation: &mut Presentation,
    pending: &mut Option<PreparedEdit>,
    update: &RetainedUpdate,
) -> Result<(), ViewerError> {
    let edit = pending.as_ref().expect("prepared resource edit");
    let reservation = admit(context, presentation, edit)?;
    let edit = pending.take().expect("admitted resource edit");
    let (gpu, pipelines) = resident.scene_and_pipelines_mut();
    let (device, authority) = (context.device(), context.submission());
    match (edit, update) {
        (PreparedEdit::Append(prepared), RetainedUpdate::AppendResources(source)) => {
            gpu.append_prepared(device, authority, pipelines, prepared, source)?;
        }
        (PreparedEdit::Texture(replacement), _) => {
            gpu.replace_texture_prepared(device, authority, pipelines, &replacement)?;
        }
        (PreparedEdit::Mesh(replacement), _) => {
            gpu.replace_mesh_prepared(device, replacement)?;
        }
        (PreparedEdit::Append(_), _) => {
            return Err(ViewerError::Driver(
                "an appended resource edit lost its update".into(),
            ));
        }
    }
    gpu.retain_append_reservation(reservation);
    Ok(())
}
