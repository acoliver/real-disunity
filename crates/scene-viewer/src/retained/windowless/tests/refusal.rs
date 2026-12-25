//! A settings refusal reaches the driver once, in order, whatever main does while the refused
//! frame is still on the render thread.
//!
//! The budget admits startup and nothing more than `HEADROOM` above it, so turning mesh alpha on,
//! which needs three more 64 by 64 targets, is refused.

use super::{WindowlessRetained, host};
use crate::render_thread::gate::Gate;
use crate::renderer::retained_tests::resource_budget::reflection_source_with_unused_blend;
use crate::{
    PresentationBudget, PresentationBudgetPolicy, RetainedCaptureOutcome, RetainedDriver,
    RetainedEvent, RetainedHost, RetainedTick, RetainedUpdate, SharedGpu, ViewerError,
};
use std::{cell::RefCell, rc::Rc, sync::mpsc};
use worldrunner_render_gpu::configuration::ConfigurationError;
use worldrunner_render_plan::{
    SceneAppend, SceneCamera, SceneEffects, SceneTexture, TexelFormat, TextureColorSpace,
};
use worldrunner_render_scene::CameraPose;

/// Less than the 64 by 64 by 4 by 3 bytes the mesh alpha targets need.
const HEADROOM: u64 = 16 * 1024;

type Action = Box<dyn FnOnce(&mut RetainedHost)>;
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RestoredView {
    pose: CameraPose,
    lens: SceneCamera,
    effects: Option<SceneEffects>,
}

#[derive(Default)]
pub(super) struct Recorder {
    pub(super) events: Rc<RefCell<Vec<RetainedEvent>>>,
    /// Runs inside the next update.
    pub(super) in_update: Rc<RefCell<Option<Action>>>,
    /// The camera and effects each refusal showed the driver.
    pub(super) restored: Rc<RefCell<Vec<RestoredView>>>,
    /// The error the next offscreen frame's event returns.
    pub(super) fail_frame: Rc<RefCell<Option<String>>>,
}

impl RetainedDriver for Recorder {
    fn update(&mut self, host: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        let action = self.in_update.borrow_mut().take();
        if let Some(action) = action {
            action(host);
        }
        Ok(())
    }

    fn event(
        &mut self,
        host: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        self.events.borrow_mut().push(event.clone());
        match event {
            RetainedEvent::SettingsRefused { .. } => {
                let (pose, lens, effects) = host.retained_camera_and_effects();
                self.restored.borrow_mut().push(RestoredView {
                    pose,
                    lens,
                    effects: effects.cloned(),
                });
                Ok(())
            }
            RetainedEvent::Presented { .. } | RetainedEvent::RenderedOffscreen { .. } => {
                self.fail_frame.borrow_mut().take().map_or(Ok(()), Err)
            }
            _ => Ok(()),
        }
    }
}

/// Opens its gate when dropped, so a failed assertion does not leave the run waiting on it.
pub(super) struct Held(pub(super) Gate);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.open();
    }
}

fn budgeted_host_with_passes(
    policy: PresentationBudgetPolicy,
    passes: worldrunner_render_scene::compositor::GamePasses,
) -> RetainedHost {
    let mut host = host(reflection_source_with_unused_blend());
    host.options.presentation_budget = policy;
    host.options.game.passes = passes;
    host
}

/// The presentation bytes startup needs, measured with the same game inventory as the run.
fn startup_bytes_with_passes(passes: worldrunner_render_scene::compositor::GamePasses) -> u64 {
    let mut driver = Recorder::default();
    let mut run = budgeted_host_with_passes(
        PresentationBudgetPolicy::Derived {
            headroom_bytes: 0,
            granularity_bytes: 1,
            cap_bytes: None,
        },
        passes,
    )
    .windowless(&mut driver, None)
    .unwrap();
    assert!(run.frame_settled().unwrap());
    let bytes = run.host().statistics().unwrap().presentation_budget_bytes;
    run.shutdown().unwrap();
    bytes
}

/// A run that has drawn its first frame under the fixed budget.
pub(super) fn start(driver: &mut Recorder, gpu: Option<SharedGpu>) -> WindowlessRetained<'_> {
    start_with_passes(
        driver,
        gpu,
        worldrunner_render_scene::compositor::GamePasses::new(),
    )
}

pub(super) fn start_with_passes(
    driver: &mut Recorder,
    gpu: Option<SharedGpu>,
    passes: worldrunner_render_scene::compositor::GamePasses,
) -> WindowlessRetained<'_> {
    let budget = PresentationBudget(startup_bytes_with_passes(passes.clone()) + HEADROOM);
    let mut run = budgeted_host_with_passes(budget.into(), passes)
        .windowless(driver, gpu)
        .unwrap();
    assert!(run.frame_settled().unwrap(), "startup fits the budget");
    // Frees the startup frame's slot, so that two held frames can both be admitted.
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    run
}

/// Waits for the preparation worker of the last staged edit, so the next frame finds it ready.
pub(super) fn finish_preparation(host: &mut RetainedHost) {
    let entry = host.staged_preparations.back_mut().expect("a staged edit");
    let worker = entry.scene.take().expect("the edit rebuilds the scene");
    let prepared = worker.recv().expect("the preparation worker answers");
    let (send, receive) = mpsc::sync_channel(1);
    send.send(prepared).expect("the receiver is held");
    entry.scene = Some(receive);
}

pub(super) fn mesh_alpha_update(host: &RetainedHost) -> RetainedUpdate {
    let effects = host.scene().effects().unwrap().clone();
    RetainedUpdate::Settings(Box::new(effects.with_mesh_alpha(true)))
}

/// Accepts the settings edit the budget refuses and returns its generation.
pub(super) fn refused_edit(run: &mut WindowlessRetained<'_>) -> u64 {
    let update = mesh_alpha_update(run.host());
    run.host_mut().apply(update).unwrap();
    finish_preparation(run.host_mut());
    run.host().accepted_generation()
}

pub(super) fn moved_camera() -> RetainedUpdate {
    RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: CameraPose {
            eye_millimeters: [0, -3000, 2000],
            target_millimeters: [0; 3],
        },
        lens: crate::tests::options().camera,
    }
}

pub(super) fn hold(run: &mut WindowlessRetained<'_>) -> Held {
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    Held(gate)
}

/// Lets the held frames finish on the render thread without main taking their results.
pub(super) fn release_and_drain(run: &WindowlessRetained<'_>, held: &Held) {
    held.0.open();
    let remote = run.session.host.remote.as_ref().expect("a remote renderer");
    remote.drain_handle().drain().unwrap();
}

pub(super) fn refusals(events: &RefCell<Vec<RetainedEvent>>) -> Vec<u64> {
    events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            RetainedEvent::SettingsRefused { generation, .. } => Some(*generation),
            _ => None,
        })
        .collect()
}

pub(super) fn assert_refused_once(
    run: &WindowlessRetained<'_>,
    events: &RefCell<Vec<RetainedEvent>>,
    generation: u64,
) {
    assert_eq!(refusals(events), [generation], "SettingsRefused deliveries");
    assert!(
        !run.session.needs_redraw(),
        "the refused update is not retried"
    );
}

#[test]
fn the_fixed_budget_admits_startup_and_refuses_the_mesh_alpha_edit_alone() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let generation = refused_edit(&mut run);
    run.frame_settled().unwrap();
    assert_refused_once(&run, &events, generation);
    assert_eq!(run.host().published_generation(), 0);
    run.shutdown().unwrap();
}

#[test]
fn a_budget_error_without_a_refusal_is_still_an_error() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let texture = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 1024,
        height: 1024,
        mips: 1,
        bytes: vec![7; 1024 * 1024 * 4].into(),
    };
    run.host_mut()
        .apply(RetainedUpdate::AppendResources(SceneAppend {
            textures: vec![texture],
            materials: Vec::new(),
            meshes: Vec::new(),
        }))
        .unwrap();
    let result = run.frame_settled();
    assert!(
        matches!(
            result,
            Err(ViewerError::Configuration(
                ConfigurationError::Budget { .. }
            ))
        ),
        "{result:?}"
    );
    assert!(refusals(&events).is_empty());
}

#[test]
fn shutdown_with_a_refused_frame_out_reports_the_refusal_before_the_capture() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let held = hold(&mut run);
    let generation = refused_edit(&mut run);
    let capture = run.host_mut().request_capture(generation).unwrap();
    // `frame` would wait for the captured frame, so only send it.
    run.session.redraw_remote().unwrap();
    held.0.wait_for_arrivals(1);
    held.0.open();
    run.shutdown().unwrap();
    assert_refused_once(&run, &events, generation);
    let events = events.borrow();
    let refused = events
        .iter()
        .position(|event| matches!(event, RetainedEvent::SettingsRefused { .. }));
    let cancelled = events.iter().position(|event| {
        matches!(event, RetainedEvent::Capture { id, outcome: RetainedCaptureOutcome::Cancelled, .. } if *id == capture)
    });
    assert!(cancelled.is_some(), "{events:?}");
    assert!(refused < cancelled, "{events:?}");
}

#[test]
fn an_earlier_frame_returned_with_the_refused_one_does_not_drop_the_refusal() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let held = hold(&mut run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    let generation = refused_edit(&mut run);
    run.frame().unwrap();
    held.0.open();
    let settled = run.settle();
    assert!(
        settled.is_ok(),
        "the refusal ended the run: {:?}",
        settled.err()
    );
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

#[test]
fn a_refusal_taken_during_an_update_with_no_capture_waiting_does_not_end_the_run() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let in_update = driver.in_update.clone();
    let mut run = start(&mut driver, None);
    let held = hold(&mut run);
    let generation = refused_edit(&mut run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    let gate = held.0.clone();
    *in_update.borrow_mut() = Some(Box::new(move |host: &mut RetainedHost| {
        gate.open();
        // Borrowing the host waits for the refused frame and applies what it returned.
        host.lent();
    }));
    let drawn = run.frame().and_then(|_| run.settle());
    assert!(
        drawn.is_ok(),
        "the refusal ended the run: {:?}",
        drawn.err()
    );
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

#[test]
fn a_capture_requested_for_the_refused_generation_is_rejected() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let held = hold(&mut run);
    let generation = refused_edit(&mut run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    release_and_drain(&run, &held);
    let requested = run.host_mut().request_capture(generation);
    assert_eq!(
        requested,
        Err(crate::CaptureRequestError::UnknownGeneration { generation }),
        "a request for a discarded generation would never complete"
    );
    run.settle().unwrap();
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

#[test]
fn a_recipe_capture_requested_for_the_refused_generation_is_rejected() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let held = hold(&mut run);
    let generation = refused_edit(&mut run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    release_and_drain(&run, &held);
    let recipe = super::frame_reports::plain_recipe();
    let requested = run.host_mut().request_capture_recipe(generation, recipe);
    assert_eq!(
        requested,
        Err(crate::CaptureRequestError::UnknownGeneration { generation }),
        "a request for a discarded generation would never complete"
    );
    run.settle().unwrap();
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

#[test]
fn a_first_drawable_request_while_the_refused_frame_is_out_is_rejected() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let held = hold(&mut run);
    let generation = refused_edit(&mut run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    release_and_drain(&run, &held);
    let requested = run.host_mut().request_first_presented_drawable(generation);
    assert!(
        matches!(
            requested,
            Err(crate::FirstPresentedDrawableRequestError::Superseded { generation: refused, .. })
                if refused == generation
        ),
        "a request for a discarded generation would stay pending: {requested:?}"
    );
    run.settle().unwrap();
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

#[test]
fn an_edit_accepted_after_the_refusal_publishes() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let generation = refused_edit(&mut run);
    run.frame_settled().unwrap();
    run.host_mut().apply(moved_camera()).unwrap();
    let later = run.host().accepted_generation();
    run.frame_settled().unwrap();
    assert_eq!(run.host().published_generation(), later);
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

#[test]
fn a_refusal_shows_the_restored_view_after_a_newer_edit() {
    let mut driver = Recorder::default();
    let restored = driver.restored.clone();
    let mut run = start(&mut driver, None);
    let (pose, lens, _) = run.host().published.camera;
    let effects = run.host().scene().effects().cloned();
    let held = hold(&mut run);
    let generation = refused_edit(&mut run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    release_and_drain(&run, &held);
    // Main applies the rollback here, before the driver hears of the refusal.
    assert!(run.host_mut().request_capture(generation).is_err());
    let newer = mesh_alpha_update(run.host());
    run.host_mut().apply(newer).unwrap();
    run.settle().unwrap();
    let first = restored.borrow().first().cloned();
    assert_eq!(
        first,
        Some(RestoredView {
            pose,
            lens,
            effects
        })
    );
    run.shutdown().unwrap();
}
