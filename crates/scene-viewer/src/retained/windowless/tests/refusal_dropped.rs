//! What a settings refusal discards never comes back: updates and requests main accepted before
//! it knew of the refusal, whether it still held them or had already sent them.

use super::WindowlessRetained;
use super::game_screen::shared;
use super::refusal::{
    Held, Recorder, assert_refused_once, finish_preparation, hold, moved_camera, refusals,
    refused_edit, release_and_drain, start,
};
use crate::renderer::retained_tests::offscreen::clearing_operations;
use crate::{
    FirstPresentedDrawableFailure, FirstPresentedDrawableOutcome, OffscreenOutcome,
    PresentationBudget, RetainedEvent, RetainedUpdate, SceneContent, SceneReplacementOutcome,
};
use std::cell::RefCell;
use worldrunner_render_plan::{TextureFilter, TextureSampler, TextureWrap};
use worldrunner_render_scene::simulation::UiTarget;
use worldrunner_world_simulation::graphics::RenderTextureId;

/// Sends the settings edit the budget refuses and holds its frame on the render thread.
fn send_refused(run: &mut WindowlessRetained<'_>) -> (Held, u64) {
    let held = hold(run);
    let generation = refused_edit(run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    (held, generation)
}

fn accept_camera(run: &mut WindowlessRetained<'_>) {
    run.host_mut().apply(moved_camera()).unwrap();
}

/// Nothing accepted before the refusal published, and an edit accepted after it does.
fn assert_only_a_later_edit_publishes(run: &mut WindowlessRetained<'_>) {
    assert_eq!(
        run.host().published_generation(),
        0,
        "a discarded update published"
    );
    assert_eq!(
        run.host().published.camera.0,
        crate::tests::START_CAMERA.pose
    );
    accept_camera(run);
    let later = run.host().accepted_generation();
    run.frame_settled().unwrap();
    assert_eq!(run.host().published_generation(), later);
}

#[test]
fn an_edit_still_staged_when_the_refusal_arrives_is_not_published() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let (held, generation) = send_refused(&mut run);
    accept_camera(&mut run);
    release_and_drain(&run, &held);
    // Takes the refusal, then sends whatever main still holds.
    run.frame_settled().unwrap();
    assert_only_a_later_edit_publishes(&mut run);
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

#[test]
fn an_edit_already_sent_when_the_refusal_arrives_is_not_published() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let (held, generation) = send_refused(&mut run);
    accept_camera(&mut run);
    run.frame().unwrap();
    held.0.open();
    run.settle().unwrap();
    assert_only_a_later_edit_publishes(&mut run);
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

/// A collection applies main's packet as a frame does. The session sends none while a frame is
/// out, so the test sends it to the thread itself.
#[test]
fn a_stale_edit_that_arrives_with_a_collection_is_not_published() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let (held, generation) = send_refused(&mut run);
    accept_camera(&mut run);
    let packet = run.session.host.stage_packet();
    let remote = run.session.host.remote.as_mut().expect("a remote renderer");
    remote.collect(packet).unwrap();
    held.0.open();
    run.settle().unwrap();
    // A collection publishes nothing; the next frame publishes whatever it queued.
    run.frame_settled().unwrap();
    assert_only_a_later_edit_publishes(&mut run);
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

/// Accepts a whole-scene replacement with room to publish, prepared and still staged.
fn accept_replacement(run: &mut WindowlessRetained<'_>) -> u64 {
    let content = SceneContent {
        scene: crate::renderer::retained_tests::source(),
        camera: crate::tests::START_CAMERA,
        game: crate::GameRendering::default(),
        settings: Some(crate::FrameSettings {
            frame_profile: crate::tests::CLAMP,
            shadows: None,
            presentation_budget: PresentationBudget(1 << 30).into(),
        }),
    };
    run.host_mut()
        .apply(RetainedUpdate::ReplaceScene(Box::new(content)))
        .unwrap();
    finish_preparation(run.host_mut());
    run.host().accepted_generation()
}

fn replacements(events: &RefCell<Vec<RetainedEvent>>) -> Vec<(u64, SceneReplacementOutcome)> {
    events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            RetainedEvent::SceneReplacement {
                generation,
                outcome,
            } => Some((*generation, outcome.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_replacement_still_staged_when_the_refusal_arrives_is_cancelled_once() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let (held, generation) = send_refused(&mut run);
    let dropped = accept_replacement(&mut run);
    release_and_drain(&run, &held);
    run.frame_settled().unwrap();
    let cancelled = [(dropped, SceneReplacementOutcome::Cancelled)];
    assert_eq!(replacements(&events), cancelled);
    assert_only_a_later_edit_publishes(&mut run);
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
    assert_eq!(replacements(&events), cancelled);
}

#[test]
fn a_replacement_already_sent_when_the_refusal_arrives_is_cancelled_once() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let (held, generation) = send_refused(&mut run);
    let dropped = accept_replacement(&mut run);
    run.frame().unwrap();
    held.0.open();
    run.settle().unwrap();
    let cancelled = [(dropped, SceneReplacementOutcome::Cancelled)];
    assert_eq!(replacements(&events), cancelled);
    assert_only_a_later_edit_publishes(&mut run);
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
    assert_eq!(replacements(&events), cancelled);
}

/// A request for `generation` ended once, as superseded, after the refusal was reported.
fn assert_superseded_once(events: &RefCell<Vec<RetainedEvent>>, generation: u64) {
    let events = events.borrow();
    let refused = events
        .iter()
        .position(|event| matches!(event, RetainedEvent::SettingsRefused { .. }));
    let drawables: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            RetainedEvent::FirstPresentedDrawable {
                generation,
                outcome,
            } => Some((*generation, outcome.clone())),
            _ => None,
        })
        .collect();
    let superseded =
        FirstPresentedDrawableOutcome::Failed(FirstPresentedDrawableFailure::Superseded);
    assert_eq!(drawables, [(generation, superseded)]);
    let delivered = events
        .iter()
        .position(|event| matches!(event, RetainedEvent::FirstPresentedDrawable { .. }));
    assert!(refused < delivered, "{events:?}");
}

#[test]
fn an_unsent_first_drawable_request_is_superseded_when_the_refusal_arrives() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let (held, generation) = send_refused(&mut run);
    // The frame is still out, so main has nothing to reject the request by.
    let requested = run.host_mut().request_first_presented_drawable(generation);
    assert_eq!(requested, Ok(()));
    release_and_drain(&run, &held);
    run.settle().unwrap();
    assert_superseded_once(&events, generation);
    run.frame_settled().unwrap();
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
    assert_superseded_once(&events, generation);
}

#[test]
fn a_first_drawable_request_in_a_stale_packet_is_superseded_once() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let (held, generation) = send_refused(&mut run);
    let requested = run.host_mut().request_first_presented_drawable(generation);
    assert_eq!(requested, Ok(()));
    run.frame().unwrap();
    held.0.open();
    run.settle().unwrap();
    assert_superseded_once(&events, generation);
    run.frame_settled().unwrap();
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
    assert_superseded_once(&events, generation);
}

#[test]
fn a_stale_packet_drops_its_edit_and_keeps_its_ui_target() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let (held, generation) = send_refused(&mut run);
    accept_camera(&mut run);
    let sampler = TextureSampler {
        filter: TextureFilter::Point,
        wrap_u: TextureWrap::Clamp,
        wrap_v: TextureWrap::Clamp,
    };
    let target = UiTarget::new(RenderTextureId::from_bits(1), None, sampler).unwrap();
    run.host_mut().show_ui_textures(vec![target.clone()]);
    run.frame().unwrap();
    held.0.open();
    run.settle().unwrap();
    assert_eq!(run.host_mut().lent().ui_targets, [target]);
    assert_only_a_later_edit_publishes(&mut run);
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

#[test]
fn a_stale_packet_drops_its_edit_and_enqueues_its_offscreen_offer() {
    let (gpu, device, authority) = shared();
    let (operations, _image, _runtime) = clearing_operations(&device, &authority);
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, Some(gpu));
    let (held, generation) = send_refused(&mut run);
    accept_camera(&mut run);
    let receipt = run.host_mut().offer_program_entries(operations);
    run.frame().unwrap();
    held.0.open();
    run.settle().unwrap();
    assert!(
        matches!(receipt.outcome(), OffscreenOutcome::Enqueued(_)),
        "{:?}",
        receipt.outcome()
    );
    assert_only_a_later_edit_publishes(&mut run);
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

/// Arms a paired delivery, so the next frame goes through `redraw_remote_paired`. The refusal
/// comes before the guard is compared with anything, so only its deadline matters.
#[cfg(all(feature = "test-support", target_os = "linux"))]
fn arm_paired(run: &mut WindowlessRetained<'_>, generation: u64) {
    use crate::renderer::{ExpectedPending, ExpectedRoute, OriginalGuard, ScreenRoute};
    use std::time::{Duration, Instant};
    use worldrunner_render_scene::{SceneView, Viewport};

    let viewport = Viewport {
        width: 64,
        height: 64,
    };
    let camera = crate::tests::START_CAMERA;
    let view =
        SceneView::with_convention(camera.pose, camera.lens, viewport, camera.convention).unwrap();
    let expected = ExpectedPending {
        id: 0,
        generation,
        frame: 1,
        time: Duration::ZERO,
        scene: crate::SceneStatistics::default(),
        history: crate::TemporalHistoryReset::None,
        viewport,
    };
    let original = OriginalGuard::new(
        Instant::now() + Duration::from_secs(30),
        None,
        &view,
        0,
        ExpectedRoute::NoOffer,
        ScreenRoute::Stock,
        None,
    );
    run.session
        .paired_delivery_arm((expected, original))
        .expect("an unarmed session");
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
#[test]
fn an_earlier_frame_returned_with_a_refused_paired_frame_does_not_drop_the_refusal() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let in_update = driver.in_update.clone();
    let mut run = start(&mut driver, None);
    let held = hold(&mut run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    let generation = refused_edit(&mut run);
    arm_paired(&mut run, generation);
    // The paired frame waits for the earlier one, so the update just before it opens the gate.
    let gate = held.0.clone();
    *in_update.borrow_mut() = Some(Box::new(move |_: &mut crate::RetainedHost| gate.open()));
    let drawn = run.frame().and_then(|_| run.settle());
    assert!(
        drawn.is_ok(),
        "the refusal ended the run: {:?}",
        drawn.err()
    );
    assert_refused_once(&run, &events, generation);
    run.shutdown().unwrap();
}

fn shutdown_with_queued_replacement(refuse: bool) -> (Vec<(u64, SceneReplacementOutcome)>, usize) {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let gate = hold(&mut run);
    let generation = if refuse {
        Some(refused_edit(&mut run))
    } else {
        None
    };
    run.frame().unwrap();
    gate.0.wait_for_arrivals(1);
    let replacement = accept_replacement(&mut run);
    run.frame().unwrap();
    run.session.host.remote.as_mut().unwrap().open_on_stop = Some(gate.0.clone());
    run.shutdown().unwrap();
    if let Some(generation) = generation {
        assert_refused_once(&run, &events, generation);
    }
    let refusal_count = refusals(&events).len();
    assert_ne!(replacement, 0);
    (replacements(&events), refusal_count)
}

#[test]
fn shutdown_cancels_a_replacement_in_a_packet_dropped_after_refusal() {
    let (outcomes, refusals) = shutdown_with_queued_replacement(true);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].1, SceneReplacementOutcome::Cancelled);
    assert_eq!(refusals, 1);
}

#[test]
fn shutdown_cancels_a_replacement_in_a_packet_dropped_without_refusal() {
    let (outcomes, refusals) = shutdown_with_queued_replacement(false);
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].1, SceneReplacementOutcome::Cancelled);
    assert_eq!(refusals, 0);
}

fn shutdown_with_queued_drawable(refuse: bool) -> Vec<RetainedEvent> {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let mut run = start(&mut driver, None);
    let gate = hold(&mut run);
    let generation = if refuse {
        Some(refused_edit(&mut run))
    } else {
        run.host_mut().apply(moved_camera()).unwrap();
        Some(run.host().accepted_generation())
    };
    run.frame().unwrap();
    gate.0.wait_for_arrivals(1);
    let requested_generation = generation.expect("request generation");
    run.host_mut()
        .request_first_presented_drawable(requested_generation)
        .unwrap();
    run.frame().unwrap();
    run.session.host.remote.as_mut().unwrap().open_on_stop = Some(gate.0.clone());
    run.shutdown().unwrap();
    events.borrow().clone()
}

#[test]
fn shutdown_supersedes_a_drawable_for_the_refused_generation_in_a_dropped_packet() {
    let events = shutdown_with_queued_drawable(true);
    let superseded = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                RetainedEvent::FirstPresentedDrawable {
                    outcome: FirstPresentedDrawableOutcome::Failed(
                        FirstPresentedDrawableFailure::Superseded
                    ),
                    ..
                }
            )
        })
        .count();
    assert_eq!(superseded, 1, "{events:?}");
}

#[test]
fn shutdown_reports_one_shutdown_drawable_without_a_refusal() {
    let events = shutdown_with_queued_drawable(false);
    let outcomes: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            RetainedEvent::FirstPresentedDrawable { outcome, .. } => Some(outcome),
            _ => None,
        })
        .collect();
    assert_eq!(
        outcomes,
        [&FirstPresentedDrawableOutcome::Failed(
            FirstPresentedDrawableFailure::Shutdown
        )]
    );
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
#[test]
fn an_earlier_frame_returned_with_a_refused_paired_frame_reports_refusal_before_drawable() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let in_update = driver.in_update.clone();
    let mut run = start(&mut driver, None);
    let held = hold(&mut run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    let generation = refused_edit(&mut run);
    arm_paired(&mut run, generation);
    run.host_mut()
        .request_first_presented_drawable(generation)
        .unwrap();
    let gate = held.0.clone();
    *in_update.borrow_mut() = Some(Box::new(move |_: &mut crate::RetainedHost| gate.open()));
    run.frame().and_then(|_| run.settle()).unwrap();

    let events = events.borrow();
    let refusal = events
        .iter()
        .position(|event| matches!(event, RetainedEvent::SettingsRefused { generation: refused, .. } if *refused == generation));
    let superseded = events.iter().position(|event| {
        matches!(event, RetainedEvent::FirstPresentedDrawable {
            generation: requested,
            outcome: FirstPresentedDrawableOutcome::Failed(FirstPresentedDrawableFailure::Superseded),
        } if *requested == generation)
    });
    assert!(
        matches!((refusal, superseded), (Some(refusal), Some(superseded)) if refusal < superseded),
        "SettingsRefused must precede Superseded drawable: {events:?}"
    );
    drop(events);
    run.shutdown().unwrap();
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
#[test]
fn a_driver_error_from_an_earlier_frame_does_not_drop_a_paired_refusal() {
    let mut driver = Recorder::default();
    let events = driver.events.clone();
    let in_update = driver.in_update.clone();
    let fail_frame = driver.fail_frame.clone();
    let mut run = start(&mut driver, None);
    let held = hold(&mut run);
    run.frame().unwrap();
    held.0.wait_for_arrivals(1);
    let generation = refused_edit(&mut run);
    arm_paired(&mut run, generation);
    *fail_frame.borrow_mut() = Some("earlier frame".into());
    let gate = held.0.clone();
    *in_update.borrow_mut() = Some(Box::new(move |_: &mut crate::RetainedHost| gate.open()));
    let drawn = run.frame().and_then(|_| run.settle());
    assert!(
        matches!(&drawn, Err(crate::ViewerError::Driver(error)) if error == "earlier frame"),
        "expected the driver's error: {:?}",
        drawn.err()
    );
    // The run already reported its error; only the deliveries matter from here.
    let _ = run.shutdown();
    assert_eq!(refusals(&events), [generation]);
}
