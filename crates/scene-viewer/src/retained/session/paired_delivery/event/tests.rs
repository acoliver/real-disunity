use super::{Notice, classify};
use crate::{
    RetainedCaptureObservation, RetainedCaptureOutcome, RetainedEvent, TemporalHistoryReset,
    renderer::ExpectedPending,
};
use std::time::Duration;
use worldrunner_render_scene::{Viewport, draw::SceneStatistics, offscreen::RgbaImage};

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

fn complete(e: &ExpectedPending) -> RetainedCaptureOutcome {
    RetainedCaptureOutcome::Completed {
        frame: e.frame,
        observation: Box::new(RetainedCaptureObservation {
            final_sample: crate::RetainedCaptureSample {
                frame: 0,
                ordinal: 0,
                renderer_generation: 0,
                scene_submission: 1,
                submission: 1,
            },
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
    }
}

fn notice(e: &ExpectedPending, outcome: RetainedCaptureOutcome) -> RetainedEvent {
    RetainedEvent::Capture {
        id: e.id,
        generation: e.generation,
        outcome,
    }
}

#[test]
fn borrows_the_actual_rgba_image_and_ignores_unrelated_events() {
    let e = expected();
    let event = notice(&e, complete(&e));
    let RetainedEvent::Capture {
        outcome: RetainedCaptureOutcome::Completed { image, .. },
        ..
    } = &event
    else {
        panic!("test event was not completed");
    };
    let Notice::Image(actual) = classify(&e, &event) else {
        panic!("matching completed event was not accepted");
    };
    assert!(std::ptr::eq(image, actual));
    let other = RetainedEvent::Capture {
        id: e.id + 1,
        generation: e.generation,
        outcome: RetainedCaptureOutcome::Cancelled,
    };
    assert!(matches!(classify(&e, &other), Notice::Unrelated));
    assert!(matches!(
        classify(&e, &RetainedEvent::Presented { frame: e.frame }),
        Notice::Unrelated
    ));
}

#[test]
fn rejects_each_frozen_frame_field_and_both_generation_fields() {
    let e = expected();
    let variants = [
        ExpectedPending {
            frame: e.frame + 1,
            ..expected()
        },
        ExpectedPending {
            generation: e.generation + 1,
            ..expected()
        },
        ExpectedPending {
            time: e.time + Duration::from_millis(1),
            ..expected()
        },
        ExpectedPending {
            scene: SceneStatistics {
                decals_visible: 1,
                ..e.scene
            },
            ..expected()
        },
        ExpectedPending {
            history: TemporalHistoryReset::CameraCut,
            ..expected()
        },
        ExpectedPending {
            viewport: Viewport {
                width: 2,
                height: 3,
            },
            ..expected()
        },
    ];
    for wrong in variants {
        assert!(matches!(
            classify(&e, &notice(&e, complete(&wrong))),
            Notice::Invalid
        ));
    }
    assert!(matches!(
        classify(
            &e,
            &notice(
                &ExpectedPending {
                    generation: e.generation + 1,
                    ..expected()
                },
                complete(&e)
            )
        ),
        Notice::Invalid
    ));
}

#[test]
fn rejects_short_and_extra_tight_image_bytes() {
    let e = expected();
    for len in [23, 25] {
        let mut outcome = complete(&e);
        let RetainedCaptureOutcome::Completed { image, .. } = &mut outcome else {
            unreachable!()
        };
        image.pixels.resize(len, 0);
        assert!(matches!(
            classify(&e, &notice(&e, outcome)),
            Notice::Invalid
        ));
    }
}

#[test]
fn rejects_matching_cancellation_and_recipe_completion() {
    let e = expected();
    let RetainedCaptureOutcome::Completed {
        observation, image, ..
    } = complete(&e)
    else {
        unreachable!()
    };
    let mut products = Box::<crate::RetainedCaptureProducts>::default();
    products.srgb8 = Some(image);
    let recipe = RetainedCaptureOutcome::RecipeCompleted {
        frame: e.frame,
        observation,
        time: e.time,
        products,
    };
    assert!(matches!(classify(&e, &notice(&e, recipe)), Notice::Invalid));
    assert!(matches!(
        classify(&e, &notice(&e, RetainedCaptureOutcome::Cancelled)),
        Notice::Invalid
    ));
}
