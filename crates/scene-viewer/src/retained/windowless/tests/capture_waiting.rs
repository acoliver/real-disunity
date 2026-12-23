use super::*;
use crate::{RetainedCaptureOutcome, RetainedEvent};
use std::{cell::RefCell, time::Instant};

const CAPTURE_CALLS: usize = 8;

#[test]
fn host_requested_capture_is_delivered_within_bounded_frame_calls() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();
    let id = run.host_mut().request_capture(0).unwrap();
    let mut capture_drawn = false;
    for _ in 0..CAPTURE_CALLS {
        if run.frame().unwrap() {
            capture_drawn = true;
            break;
        }
    }
    assert!(
        capture_drawn,
        "capture frame was not drawn within the call bound"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !capture_delivered(&events, id) {
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "drawn capture was not delivered");
        std::thread::yield_now();
    }
    run.shutdown().unwrap();
}

#[test]
fn future_generation_capture_does_not_claim_an_ordinary_draw() {
    let source = crate::renderer::retained_tests::terrain_source();
    let terrain = std::sync::Arc::new(source.terrain().unwrap().clone());
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(source.with_terrain(None).unwrap())
        .windowless(&mut driver, None)
        .unwrap();
    let (release, held) = std::sync::mpsc::sync_channel(1);
    run.host_mut().preparation_hook = Some(Box::new(move || held.recv().unwrap()));
    run.host_mut()
        .apply(RetainedUpdate::Terrain(Some(terrain)))
        .unwrap();
    let id = run.host_mut().request_capture(1).unwrap();
    assert!(!run.frame().unwrap(), "future capture is still waiting");
    assert!(has_draw(&events), "the ordinary frame was drawn");
    assert_eq!(run.host().ready_generation(), 0);
    assert!(
        !capture_delivered(&events, id),
        "future capture is unattached"
    );
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !capture_delivered(&events, id) {
        run.frame().unwrap();
        run.poll().unwrap();
        assert!(
            Instant::now() < deadline,
            "released capture was not delivered"
        );
        std::thread::yield_now();
    }
    run.shutdown().unwrap();
}

#[test]
fn refused_settings_cancellation_releases_waiting_draws() {
    use worldrunner_render_gpu::configuration::ConfigurationError;
    use worldrunner_render_plan::SceneSsr;

    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();
    // Publishing by hand must act on the renderer's host, not on the stand-in main holds.
    run.host_mut().lent();
    let scene = run.host().scene().clone();
    let options = crate::tests::options();
    run.host_mut()
        .apply(RetainedUpdate::Camera {
            convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
            pose: options.pose,
            lens: options.camera,
        })
        .unwrap();
    let effects = scene
        .effects()
        .unwrap()
        .clone()
        .with_ssr(SceneSsr {
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    run.host_mut()
        .apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    run.host_mut()
        .apply(RetainedUpdate::Remove(crate::ObjectId(0)))
        .unwrap();
    run.host_mut().publish_front();
    let generation = run.host().accepted_generation();
    let id = run.host_mut().request_capture(generation).unwrap();
    let error = crate::ViewerError::Configuration(ConfigurationError::Budget {
        required: 269_247_480,
        budget: 268_615_936,
    });
    assert!(run.host().capture_waiting());
    assert!(run.host_mut().reject_settings(&error));
    assert!(!run.host().capture_waiting());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let drawn = run.frame().unwrap();
        run.poll().unwrap();
        if drawn {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "ordinary draws stayed suppressed"
        );
        std::thread::yield_now();
    }
    assert!(capture_cancelled(&events, id));
    run.shutdown().unwrap();
}

fn has_draw(events: &RefCell<Vec<RetainedEvent>>) -> bool {
    events.borrow().iter().any(|event| {
        matches!(
            event,
            RetainedEvent::Presented { .. } | RetainedEvent::RenderedOffscreen { .. }
        )
    })
}

fn capture_delivered(events: &RefCell<Vec<RetainedEvent>>, wanted: u64) -> bool {
    events.borrow().iter().any(|event| {
        matches!(
            event,
            RetainedEvent::Capture {
                id,
                outcome: RetainedCaptureOutcome::Completed { .. },
                ..
            } if *id == wanted
        )
    })
}

fn capture_cancelled(events: &RefCell<Vec<RetainedEvent>>, wanted: u64) -> bool {
    events.borrow().iter().any(|event| {
        matches!(
            event,
            RetainedEvent::Capture {
                id,
                outcome: RetainedCaptureOutcome::Cancelled,
                ..
            } if *id == wanted
        )
    })
}
