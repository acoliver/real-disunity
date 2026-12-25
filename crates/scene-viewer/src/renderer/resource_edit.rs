//! Publishes an accepted resource edit: admits its bytes, then uploads only those bytes.
use super::{GpuContext, Presentation, Resident};
use crate::retained::resource_edits::PreparedEdit;
use crate::{RetainedUpdate, ViewerError};
use std::sync::Arc;
use worldrunner_render_gpu::configuration::AllocationReservation;
use worldrunner_render_scene::draw::{ResourceReservations, SceneGpu};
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

pub(super) fn admit(
    context: &GpuContext,
    presentation: &mut Presentation,
    edit: &PreparedEdit,
) -> Result<ResourceReservations, ViewerError> {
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
        .reserve_resources(context, edit.allocations(), None)?)
}

/// Uploads an edit after its storage has been admitted. Admission may be retried before this call,
/// but an upload is never repeated. Returns the reservations of the replaced storage, which the
/// caller holds until the device has finished with it.
pub(super) fn publish_admitted(
    context: &GpuContext,
    resident: &mut Resident,
    pending: &mut Option<PreparedEdit>,
    update: &RetainedUpdate,
    reservation: ResourceReservations,
) -> Result<Vec<Arc<AllocationReservation>>, ViewerError> {
    let Some(edit) = pending.as_ref() else {
        return Err(ViewerError::Driver(
            "admitted resource edit is missing".into(),
        ));
    };
    if !context
        .device()
        .features()
        .contains(edit.required_features())
    {
        return Err(ViewerError::UnsupportedScene(
            "streamed textures require unavailable device features",
        ));
    }
    let edit = pending.take().expect("checked pending resource edit");
    let (gpu, pipelines) = resident.scene_and_pipelines_mut();
    let (device, authority) = (context.device(), context.submission());
    match (edit, update) {
        (PreparedEdit::Append(prepared), RetainedUpdate::AppendResources(source)) => {
            gpu.append_prepared(device, authority, pipelines, prepared, source)?;
            gpu.retain_append_reservation(reservation);
            Ok(Vec::new())
        }
        (PreparedEdit::Replace(replacements), RetainedUpdate::ReplaceResources(_)) => {
            gpu.replace_resources_prepared(device, authority, pipelines, &replacements)?;
            Ok(gpu.exchange_replaced_reservations(&replacements, reservation))
        }
        _ => Err(ViewerError::Driver(
            "a prepared resource edit lost its update".into(),
        )),
    }
}
