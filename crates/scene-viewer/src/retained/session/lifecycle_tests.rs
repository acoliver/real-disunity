use super::*;
use crate::{CursorError, CursorGrabMode, RetainedCaptureOutcome, RetainedEventHost};
use std::{cell::RefCell, rc::Rc};

struct Driver {
    events: Rc<RefCell<Vec<RetainedEvent>>>,
    reject: Option<&'static str>,
}
impl RetainedDriver for Driver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        panic!("lifecycle delivery must not need a frame");
    }
    fn event(
        &mut self,
        host: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        self.events.borrow_mut().push(event.clone());
        match event {
            RetainedEvent::Input(
                RetainedInput::Occluded(true) | RetainedInput::Resized([0, 0]),
            ) => {
                assert!(matches!(
                    host.set_cursor_grab(CursorGrabMode::None),
                    Err(CursorError::Unavailable)
                ));
                assert!(matches!(
                    host.set_cursor_visible(true),
                    Err(CursorError::Unavailable)
                ));
                host.request_exit();
            }
            RetainedEvent::Capture { .. } if self.reject == Some("capture") => {
                return Err("capture failed".into());
            }
            RetainedEvent::Shutdown if self.reject == Some("shutdown") => {
                return Err("shutdown failed".into());
            }
            _ => {}
        }
        Ok(())
    }
}
fn driver() -> Driver {
    Driver {
        events: Rc::default(),
        reject: None,
    }
}
fn host() -> RetainedHost {
    RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap()
}
#[test]
fn paused_events_apply_exit_and_cursor_controls_without_updates() {
    for input in [
        RetainedInput::Occluded(true),
        RetainedInput::Resized([0, 0]),
    ] {
        let mut driver = driver();
        let mut session = Session::new(host(), &mut driver);
        session.input(input);
        assert!(session.exit_requested());
        assert!(session.host.view().unwrap().is_none());
        assert!(session.take_failure().is_none());
    }
}
#[test]
fn close_and_drop_notify_once_with_or_without_outstanding_captures() {
    for outstanding in [false, true] {
        for explicit in [false, true] {
            let mut driver = driver();
            let events = driver.events.clone();
            let mut host = host();
            if outstanding {
                host.request_capture(0).unwrap();
            }
            let mut session = Session::new(host, &mut driver);
            session.input(RetainedInput::CloseRequested);
            if explicit {
                session.shutdown().unwrap();
                session.shutdown().unwrap();
            }
            drop(session);
            let events = events.borrow();
            assert_eq!(events.last(), Some(&RetainedEvent::Shutdown));
            assert_eq!(
                events
                    .iter()
                    .filter(|e| **e == RetainedEvent::Shutdown)
                    .count(),
                1
            );
            assert_eq!(events.len(), if outstanding { 3 } else { 2 });
        }
    }
}
#[test]
fn cancellation_errors_do_not_skip_remaining_cancellations_or_shutdown() {
    let mut driver = driver();
    driver.reject = Some("capture");
    let events = driver.events.clone();
    let mut host = host();
    let first = host.request_capture(0).unwrap();
    let second = host.request_capture(0).unwrap();
    let mut session = Session::new(host, &mut driver);
    assert!(matches!(session.shutdown(), Err(ViewerError::Driver(e)) if e == "capture failed"));
    session.shutdown().unwrap();
    drop(session);
    assert_eq!(
        *events.borrow(),
        vec![
            RetainedEvent::Capture {
                id: first,
                generation: 0,
                outcome: RetainedCaptureOutcome::Cancelled
            },
            RetainedEvent::Capture {
                id: second,
                generation: 0,
                outcome: RetainedCaptureOutcome::Cancelled
            },
            RetainedEvent::Shutdown,
        ]
    );
}
#[test]
fn final_notification_error_is_returned_without_repeating_notification() {
    let mut driver = driver();
    driver.reject = Some("shutdown");
    let events = driver.events.clone();
    let mut session = Session::new(host(), &mut driver);
    assert!(matches!(session.shutdown(), Err(ViewerError::Driver(e)) if e == "shutdown failed"));
    session.shutdown().unwrap();
    drop(session);
    assert_eq!(*events.borrow(), vec![RetainedEvent::Shutdown]);
}

#[test]
fn drop_reports_a_final_callback_error_without_panicking_or_repeating_notification() {
    let mut driver = driver();
    driver.reject = Some("shutdown");
    let events = driver.events.clone();
    let session = Session::new(host(), &mut driver);
    drop(session);
    assert_eq!(*events.borrow(), vec![RetainedEvent::Shutdown]);
}

#[test]
fn shutdown_errors_during_unwind_preserve_the_original_panic() {
    use super::drop_tests::{CHILD, assert_panic_exit};
    if let Ok(scenario) = std::env::var(CHILD) {
        let mut driver = driver();
        driver.reject = Some(if scenario == "capture" {
            "capture"
        } else {
            "shutdown"
        });
        let events = driver.events.clone();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut host = host();
            host.request_capture(0).unwrap();
            host.request_capture(0).unwrap();
            let _session = Session::new(host, &mut driver);
            panic!("original application panic");
        }));
        let events = events.borrow();
        assert_eq!(events.len(), 3);
        assert!(events[..2].iter().all(|event| matches!(
            event,
            RetainedEvent::Capture {
                outcome: RetainedCaptureOutcome::Cancelled,
                ..
            }
        )));
        assert_eq!(events.last(), Some(&RetainedEvent::Shutdown));
        println!("retained unwind cleanup verified");
        std::panic::resume_unwind(result.unwrap_err());
    }
    for scenario in ["capture", "shutdown"] {
        assert_panic_exit(
            concat!(
                module_path!(),
                "::shutdown_errors_during_unwind_preserve_the_original_panic"
            ),
            scenario,
        );
    }
}

#[test]
fn replacement_outcomes_arrive_once_before_ticks_and_shutdown() {
    use crate::{RetainedUpdate, SceneContent, SceneReplacementOutcome};

    #[derive(Default)]
    struct ReplacementDriver(Vec<&'static str>);
    impl RetainedDriver for ReplacementDriver {
        fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
            self.0.push("tick");
            Ok(())
        }
        fn event(
            &mut self,
            _: &mut RetainedEventHost<'_>,
            event: &RetainedEvent,
        ) -> Result<(), String> {
            match event {
                RetainedEvent::SceneReplacement {
                    generation: 1,
                    outcome: SceneReplacementOutcome::Rejected { reason },
                } => {
                    assert_eq!(reason, "refused");
                    self.0.push("rejected");
                }
                RetainedEvent::SceneReplacement {
                    generation: 2,
                    outcome: SceneReplacementOutcome::Cancelled,
                } => self.0.push("cancelled"),
                RetainedEvent::Shutdown => self.0.push("shutdown"),
                other => panic!("unexpected event {other:?}"),
            }
            Ok(())
        }
    }

    let replacement = || {
        RetainedUpdate::ReplaceScene(Box::new(SceneContent {
            scene: crate::tests::scene(false),
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            settings: None,
        }))
    };
    let mut driver = ReplacementDriver::default();
    let mut session = Session::new(host(), &mut driver);
    session.host.apply(replacement()).unwrap();
    session.host.reject_replacement("refused".into());
    session.tick().unwrap();
    session.host.apply(replacement()).unwrap();
    session.shutdown().unwrap();
    assert_eq!(session.host.preparations_in_flight(), 0);
    session.shutdown().unwrap();
    drop(session);
    assert_eq!(driver.0, ["rejected", "tick", "cancelled", "shutdown"]);
}

#[test]
fn first_drawable_has_one_terminal_notification_before_shutdown() {
    use crate::{
        FirstPresentedDrawableFailure as Failure, FirstPresentedDrawableOutcome as Outcome,
    };

    for prior_result in [None, Some(Failure::Mapping)] {
        let mut driver = driver();
        let events = driver.events.clone();
        let mut host = host();
        host.apply(crate::RetainedUpdate::Ui(crate::retained::opaque_overlay()))
            .unwrap();
        let generation = host.accepted_generation();
        host.request_first_presented_drawable(generation).unwrap();
        if let Some(failure) = prior_result {
            host.render
                .first_drawable_events
                .push(generation, Outcome::Failed(failure));
        }

        let mut session = Session::new(host, &mut driver);
        session.shutdown().unwrap();
        session.shutdown().unwrap();
        drop(session);
        assert_eq!(
            *events.borrow(),
            [
                RetainedEvent::FirstPresentedDrawable {
                    generation,
                    outcome: Outcome::Failed(prior_result.unwrap_or(Failure::Shutdown)),
                },
                RetainedEvent::Shutdown,
            ]
        );
    }
}

#[test]
fn shutdown_rejects_scene_and_ui_edits_without_reopening_replacement_work() {
    use crate::{RetainedUpdate, SceneContent};

    let replacement = || {
        RetainedUpdate::ReplaceScene(Box::new(SceneContent {
            scene: crate::tests::scene(false),
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            settings: None,
        }))
    };
    let mut driver = driver();
    let events = driver.events.clone();
    let mut session = Session::new(host(), &mut driver);
    session.host.apply(replacement()).unwrap();
    let generation = session.host.accepted_generation();
    assert_eq!(session.host.preparations_in_flight(), 1);

    session.shutdown().unwrap();
    assert!(session.host.apply(replacement()).is_err());
    assert!(
        session
            .host
            .apply(RetainedUpdate::Ui(crate::retained::opaque_overlay()))
            .is_err()
    );
    assert_eq!(session.host.accepted_generation(), generation);
    assert_eq!(session.host.preparations_in_flight(), 0);
    session.shutdown().unwrap();
    drop(session);

    assert_eq!(
        *events.borrow(),
        [
            RetainedEvent::SceneReplacement {
                generation,
                outcome: crate::SceneReplacementOutcome::Cancelled,
            },
            RetainedEvent::Shutdown,
        ]
    );
}

#[test]
fn late_drawable_for_a_rejected_scene_releases_the_request_for_a_retry() {
    use crate::{RetainedUpdate, SceneContent};

    let replacement = || {
        RetainedUpdate::ReplaceScene(Box::new(SceneContent {
            scene: crate::tests::scene(false),
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            settings: None,
        }))
    };
    let mut driver = driver();
    let events = driver.events.clone();
    let mut session = Session::new(host(), &mut driver);
    let host = &mut session.host;
    host.apply(replacement()).unwrap();
    let rejected = host.accepted_generation();
    host.stage_render();

    // Main still sees the replacement as queued while its frame is out.
    host.request_first_presented_drawable(rejected).unwrap();
    let late = host.stage_packet();
    host.render.reject_replacement("refused".into());
    let first = host.render.take_returns();
    late.apply(&mut host.render);
    let second = host.render.take_returns();
    host.apply_returns(first);
    host.apply_returns(second);
    assert_eq!(host.ready_generation(), 0);
    session.notifications().unwrap();

    let host = &mut session.host;
    host.apply(replacement()).unwrap();
    let retry = host.accepted_generation();
    assert!(retry > rejected);
    assert_eq!(host.request_first_presented_drawable(retry), Ok(()));
    host.publish_front();
    assert_eq!(host.ready_generation(), retry);
    // Resending unchanged inputs must not replay the rejected request.
    host.stage_render();
    host.apply_render_effects();
    assert_eq!(host.render.first_drawable_generation, Some(retry));
    session.notifications().unwrap();
    session.shutdown().unwrap();
    session.shutdown().unwrap();
    drop(session);
    assert_drawable_retry_events(&events.borrow(), rejected, retry);
}

fn assert_drawable_retry_events(events: &[RetainedEvent], rejected: u64, retry: u64) {
    use crate::{
        FirstPresentedDrawableFailure as Failure, FirstPresentedDrawableOutcome as Outcome,
        SceneReplacementOutcome,
    };

    let expected = [
        RetainedEvent::SceneReplacement {
            generation: rejected,
            outcome: SceneReplacementOutcome::Rejected {
                reason: "refused".into(),
            },
        },
        RetainedEvent::FirstPresentedDrawable {
            generation: rejected,
            outcome: Outcome::Failed(Failure::Superseded),
        },
        RetainedEvent::SceneReplacement {
            generation: retry,
            outcome: SceneReplacementOutcome::Published,
        },
        RetainedEvent::FirstPresentedDrawable {
            generation: retry,
            outcome: Outcome::Failed(Failure::Shutdown),
        },
        RetainedEvent::Shutdown,
    ];
    assert_eq!(events.len(), expected.len(), "{events:?}");
    for event in &expected {
        assert!(events.contains(event), "missing {event:?} in {events:?}");
    }
    assert_eq!(events.last(), Some(&RetainedEvent::Shutdown));
}
