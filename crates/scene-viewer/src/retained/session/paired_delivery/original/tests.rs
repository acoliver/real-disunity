use super::*;
use crate::{
    RetainedCaptureObservation, RetainedCaptureOutcome, RetainedCaptureProducts,
    TemporalHistoryReset, renderer::ExpectedPending,
};
use std::time::Duration;
use worldrunner_render_scene::{Viewport, draw::SceneStatistics};

fn expected() -> ExpectedPending {
    ExpectedPending {
        id: 17,
        frame: 7,
        generation: 2,
        time: Duration::from_millis(100),
        scene: SceneStatistics::default(),
        history: TemporalHistoryReset::None,
        viewport: Viewport {
            width: 3,
            height: 2,
        },
    }
}

fn replacement(different: bool) -> ExpectedPending {
    if different {
        ExpectedPending {
            id: 18,
            ..expected()
        }
    } else {
        expected()
    }
}

fn completed(e: &ExpectedPending) -> RetainedEvent {
    RetainedEvent::Capture {
        id: e.id,
        generation: e.generation,
        outcome: RetainedCaptureOutcome::Completed {
            frame: e.frame,
            observation: Box::new(RetainedCaptureObservation {
                generation: e.generation,
                scene: e.scene,
                temporal_history_reset: e.history,
                display_diagnostic: None,
            }),
            time: e.time,
            image: RgbaImage {
                viewport: e.viewport,
                pixels: (0..24).collect(),
            },
        },
    }
}

fn unlocked() -> Delivery {
    let mut delivery = Delivery::new();
    delivery.arm(expected()).unwrap();
    delivery.unlock(&expected()).unwrap();
    delivery
}

#[test]
fn dispatch_state_distinguishes_empty_locked_and_unavailable_delivery() {
    let mut delivery = Delivery::new();
    assert!(matches!(
        delivery.dispatch_state(),
        crate::renderer::HostDispatch::Ordinary
    ));

    delivery.arm(expected()).unwrap();
    assert!(matches!(
        delivery.dispatch_state(),
        crate::renderer::HostDispatch::Guarded(expected) if expected.id == 17
    ));

    delivery.observe(&completed(&expected()));
    assert!(matches!(
        delivery.dispatch_state(),
        crate::renderer::HostDispatch::Refuse
    ));

    let mut unlocked_delivery = unlocked();
    assert!(matches!(
        unlocked_delivery.dispatch_state(),
        crate::renderer::HostDispatch::Refuse
    ));
    unlocked_delivery.observe(&completed(&expected()));
    assert!(matches!(
        unlocked_delivery.dispatch_state(),
        crate::renderer::HostDispatch::Refuse
    ));

    let mut cancelled = unlocked();
    cancelled.observe(&RetainedEvent::Capture {
        id: 17,
        generation: 2,
        outcome: RetainedCaptureOutcome::Cancelled,
    });
    assert!(matches!(
        cancelled.dispatch_state(),
        crate::renderer::HostDispatch::Refuse
    ));

    let mut refused_rearm = Delivery::new();
    refused_rearm.arm(expected()).unwrap();
    assert!(refused_rearm.arm(expected()).is_err());
    assert!(matches!(
        refused_rearm.dispatch_state(),
        crate::renderer::HostDispatch::Refuse
    ));

    let mut accepted = unlocked();
    accepted.observe(&completed(&expected()));
    assert!(matches!(
        accepted.dispatch_state(),
        crate::renderer::HostDispatch::Refuse
    ));
}

#[test]
fn accepts_one_valid_event_and_ignores_unrelated_events() {
    let mut delivery = unlocked();
    delivery.observe(&RetainedEvent::Presented { frame: 7 });
    delivery.observe(&RetainedEvent::Capture {
        id: 18,
        generation: 2,
        outcome: RetainedCaptureOutcome::Cancelled,
    });
    delivery.observe(&completed(&expected()));
    assert_eq!(
        delivery.take().as_deref(),
        Some(&(0..24).collect::<Vec<_>>()[..])
    );
    assert!(delivery.finish());
}

#[test]
fn matching_early_invalid_or_stale_event_cannot_be_rescued() {
    let mut early = Delivery::new();
    early.arm(expected()).unwrap();
    early.observe(&completed(&expected()));
    early.unlock(&expected()).unwrap_err();
    early.observe(&completed(&expected()));
    assert!(!early.finish());

    let mut invalid = unlocked();
    invalid.observe(&RetainedEvent::Capture {
        id: 17,
        generation: 2,
        outcome: RetainedCaptureOutcome::Cancelled,
    });
    invalid.observe(&completed(&expected()));
    assert!(!invalid.finish());

    let mut stale = unlocked();
    let mut wrong = completed(&expected());
    if let RetainedEvent::Capture {
        outcome: RetainedCaptureOutcome::Completed { frame, .. },
        ..
    } = &mut wrong
    {
        *frame += 1;
    }
    stale.observe(&wrong);
    stale.observe(&completed(&expected()));
    assert!(!stale.finish());
}

#[test]
fn duplicate_after_image_take_remains_sticky() {
    let mut delivery = unlocked();
    let event = completed(&expected());
    delivery.observe(&event);
    assert!(delivery.take().is_some());
    delivery.observe(&event);
    assert!(!delivery.finish());
}

#[test]
fn refused_rearm_poisoning_covers_each_live_delivery_phase() {
    for different in [false, true] {
        let mut locked = Delivery::new();
        locked.arm(expected()).unwrap();
        assert!(locked.arm(replacement(different)).is_err());
        assert!(locked.unlock(&expected()).is_err());
        locked.observe(&completed(&expected()));
        assert!(locked.take().is_none());
        assert!(!locked.finish());

        let mut unlocked_without_event = unlocked();
        assert!(unlocked_without_event.arm(replacement(different)).is_err());
        assert!(unlocked_without_event.unlock(&expected()).is_err());
        unlocked_without_event.observe(&completed(&expected()));
        assert!(unlocked_without_event.take().is_none());
        assert!(!unlocked_without_event.finish());

        let mut unlocked_with_event = unlocked();
        unlocked_with_event.observe(&completed(&expected()));
        assert!(unlocked_with_event.arm(replacement(different)).is_err());
        assert!(unlocked_with_event.unlock(&expected()).is_err());
        unlocked_with_event.observe(&completed(&expected()));
        assert!(unlocked_with_event.take().is_none());
        assert!(!unlocked_with_event.finish());

        let mut accepted = unlocked();
        accepted.observe(&completed(&expected()));
        assert!(accepted.arm(replacement(different)).is_err());
        assert!(accepted.unlock(&expected()).is_err());
        accepted.observe(&completed(&expected()));
        assert!(accepted.take().is_none());
        assert!(!accepted.finish());

        let mut accepted_taken = unlocked();
        accepted_taken.observe(&completed(&expected()));
        assert!(accepted_taken.take().is_some());
        assert!(accepted_taken.finish());
        assert!(accepted_taken.arm(replacement(different)).is_err());
        assert!(accepted_taken.unlock(&expected()).is_err());
        accepted_taken.observe(&completed(&expected()));
        assert!(accepted_taken.take().is_none());
        assert!(!accepted_taken.finish());

        let mut failed = Delivery::new();
        failed.arm(expected()).unwrap();
        failed.observe(&completed(&expected()));
        assert!(failed.arm(replacement(!different)).is_err());
        assert!(failed.unlock(&expected()).is_err());
        failed.observe(&completed(&expected()));
        assert!(failed.take().is_none());
        assert!(!failed.finish());
    }
}

#[test]
fn arm_rejects_invalid_extent_and_over_cap_without_state_or_allocation_bypass() {
    let mut zero = expected();
    zero.viewport.width = 0;
    let mut delivery = Delivery::new();
    assert!(delivery.arm(zero).is_err());
    assert!(delivery.arm(expected()).is_err());

    let mut huge = expected();
    huge.viewport = Viewport {
        width: u32::MAX,
        height: u32::MAX,
    };
    let mut delivery = Delivery::new();
    assert!(delivery.arm(huge).is_err());
    let mut over_cap = expected();
    over_cap.viewport = Viewport {
        width: 8192,
        height: 8192,
    };
    assert!(delivery.arm(over_cap).is_err());
}

#[test]
fn unlock_requires_exact_frozen_expectation_and_cannot_be_replaced_or_rearmed() {
    let mut delivery = Delivery::new();
    delivery.arm(expected()).unwrap();
    let wrong = ExpectedPending {
        frame: 8,
        ..expected()
    };
    assert!(delivery.unlock(&wrong).is_err());
    assert!(delivery.arm(expected()).is_err());
    assert!(delivery.unlock(&expected()).is_err());
    assert!(!delivery.finish());
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
#[test]
fn notify_preserves_the_original_driver_result_after_an_early_matching_event_fault() {
    struct RejectingDriver;
    impl crate::RetainedDriver for RejectingDriver {
        fn update(
            &mut self,
            _host: &mut crate::RetainedHost,
            _tick: &crate::RetainedTick,
        ) -> Result<(), String> {
            Ok(())
        }

        fn event(
            &mut self,
            _host: &mut crate::RetainedEventHost<'_>,
            _event: &RetainedEvent,
        ) -> Result<(), String> {
            Err("original event failure".into())
        }
    }

    let host =
        crate::RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = RejectingDriver;
    let mut session = super::super::Session::new(host, &mut driver);
    session.paired_delivery_arm(expected()).unwrap();
    assert_eq!(
        session.notify(&completed(&expected())),
        Err("original event failure".into())
    );
    assert_eq!(session.paired_delivery_unlock(&expected()), Err(()));
    assert!(!session.paired_delivery_finish());
}

#[test]
fn matching_cancellation_and_recipe_are_invalid() {
    for outcome in [
        RetainedCaptureOutcome::Cancelled,
        RetainedCaptureOutcome::RecipeCompleted {
            frame: 7,
            observation: Box::new(RetainedCaptureObservation {
                generation: 2,
                scene: SceneStatistics::default(),
                temporal_history_reset: TemporalHistoryReset::None,
                display_diagnostic: None,
            }),
            time: Duration::from_millis(100),
            products: Box::<RetainedCaptureProducts>::default(),
        },
    ] {
        let mut delivery = unlocked();
        delivery.observe(&RetainedEvent::Capture {
            id: 17,
            generation: 2,
            outcome,
        });
        delivery.observe(&completed(&expected()));
        assert!(!delivery.finish());
    }
}
