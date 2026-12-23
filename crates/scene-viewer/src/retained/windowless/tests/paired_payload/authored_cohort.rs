use super::authored_setup::AuthoredSetup;
use predicate::{
    AdmissionState, COHORT_LEN, CaptureWaiter, QueuedUpdate, UpdateKind, clean_startup,
    expected_world_ui_queue, request_at_generation,
};

mod predicate;
use crate::{
    RetainedUpdate,
    retained::readiness::QueuedUpdate as Queued,
    retained::windowless::WindowlessRetained,
    retained::{CaptureRequestError, RetainedHost, ViewerError},
};
use std::sync::Arc;
use worldrunner_render_scene::simulation::{UiOverlay, WorldSceneContribution};

#[derive(Debug)]
pub(super) enum AuthoredCohortError {
    DirtyStartup(String),
    GenerationOverflow,
    WrongGeneration { requested: u64, expected: u64 },
    WrongUpdateOrder,
    WorldApply(ViewerError),
    UiApply(ViewerError),
    Capture(CaptureRequestError),
    PostEnqueueState(String),
    PostRequestState(String),
}

impl AuthoredCohortError {
    pub(super) fn diagnostic(&self) -> String {
        match self {
            Self::DirtyStartup(state) => format!("dirty startup: {state:?}"),
            Self::GenerationOverflow => "generation overflow".into(),
            Self::WrongGeneration {
                requested,
                expected,
            } => {
                format!("generation {requested} does not match {expected}")
            }
            Self::WrongUpdateOrder => "authored update order mismatch".into(),
            Self::WorldApply(error) => format!("World apply: {error}"),
            Self::UiApply(error) => format!("Ui apply: {error}"),
            Self::Capture(error) => format!("capture request: {error:?}"),
            Self::PostEnqueueState(state) => format!("post-enqueue state: {state:?}"),
            Self::PostRequestState(state) => format!("post-request state: {state:?}"),
        }
    }
}

#[derive(Debug)]
pub(super) struct AuthoredCohort {
    pub capture_id: u64,
    pub expected_generation: u64,
}

/// Admit exactly the authored World→Ui pair on an already-installed windowless host.
/// The caller selects the expected generation independently and retains this result for pre-take.
pub(super) fn admit_authored_cohort(
    run: &mut WindowlessRetained<'_>,
    setup: AuthoredSetup,
    requested_generation: u64,
) -> Result<AuthoredCohort, AuthoredCohortError> {
    let initial = admission_state(run.host());
    if !clean_startup(&initial) {
        return Err(AuthoredCohortError::DirtyStartup(format!("{initial:?}")));
    }
    let expected_generation = initial
        .accepted
        .checked_add(COHORT_LEN)
        .ok_or(AuthoredCohortError::GenerationOverflow)?;
    if requested_generation != expected_generation {
        return Err(AuthoredCohortError::WrongGeneration {
            requested: requested_generation,
            expected: expected_generation,
        });
    }

    let [RetainedUpdate::World(world), RetainedUpdate::Ui(ui)] = setup.updates else {
        return Err(AuthoredCohortError::WrongUpdateOrder);
    };
    run.host_mut()
        .apply(RetainedUpdate::World(Arc::clone(&world)))
        .map_err(AuthoredCohortError::WorldApply)?;
    run.host_mut()
        .apply(RetainedUpdate::Ui(Arc::clone(&ui)))
        .map_err(AuthoredCohortError::UiApply)?;

    let queued = admission_state(run.host());
    if !expected_world_ui_queue(&queued, expected_generation)
        || !queue_has_exact_authored_updates(run.host(), &world, &ui)
    {
        return Err(AuthoredCohortError::PostEnqueueState(format!("{queued:?}")));
    }

    let capture_id = request_at_generation(requested_generation, expected_generation, || {
        run.host_mut().request_capture(expected_generation)
    })
    .map_err(
        |(requested, expected)| AuthoredCohortError::WrongGeneration {
            requested,
            expected,
        },
    )?
    .map_err(AuthoredCohortError::Capture)?;
    let after_request = admission_state(run.host());
    if !expected_world_ui_queue(&after_request, expected_generation)
        || after_request.capture_events != 0
        || after_request.captures_waiting
            != [CaptureWaiter {
                id: capture_id,
                generation: expected_generation,
                requires_pages: false,
            }]
    {
        return Err(AuthoredCohortError::PostRequestState(format!(
            "{after_request:?}"
        )));
    }

    Ok(AuthoredCohort {
        capture_id,
        expected_generation,
    })
}

fn admission_state(host: &RetainedHost) -> AdmissionState {
    let readiness = &host.render.readiness;
    let queue = host
        .preparations_for_test()
        .into_iter()
        .map(|item| QueuedUpdate {
            generation: item.generation,
            kind: match &item.update {
                Queued::Edit(RetainedUpdate::World(_)) => UpdateKind::World,
                Queued::Edit(RetainedUpdate::Ui(_)) => UpdateKind::Ui,
                _ => UpdateKind::Other,
            },
        })
        .collect();
    let captures_waiting = host
        .render
        .captures
        .waiting
        .iter()
        .map(|&(id, generation, requires_pages)| CaptureWaiter {
            id,
            generation,
            requires_pages,
        })
        .collect();
    AdmissionState {
        // Main owns the accepted generation; the renderer's copy is refreshed when a frame is staged.
        accepted: host.progress().accepted,
        ready: readiness.ready,
        published: readiness.published,
        queue,
        captures_waiting,
        capture_events: host.render.captures.events.len(),
    }
}

fn queue_has_exact_authored_updates(
    host: &RetainedHost,
    expected_world: &Arc<WorldSceneContribution>,
    expected_ui: &Arc<UiOverlay>,
) -> bool {
    let preparations = host.preparations_for_test();
    if preparations.len() != 2 {
        return false;
    }
    let mut queued = preparations.into_iter();
    let (Some(world), Some(ui)) = (queued.next(), queued.next()) else {
        return false;
    };
    match (&world.update, &ui.update) {
        (
            crate::retained::readiness::QueuedUpdate::Edit(RetainedUpdate::World(actual_world)),
            crate::retained::readiness::QueuedUpdate::Edit(RetainedUpdate::Ui(actual_ui)),
        ) => Arc::ptr_eq(actual_world, expected_world) && Arc::ptr_eq(actual_ui, expected_ui),
        _ => false,
    }
}
