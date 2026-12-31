use super::*;

fn fixed_capture_pool_host(pool: u64, slots: usize) -> RetainedHost {
    let mut options = crate::tests::options();
    options.size = [1, 1];
    options.capture_pool = crate::CapturePoolPolicy::Fixed(pool);
    RetainedHost::new(crate::tests::scene(false), options)
        .unwrap()
        .with_capture_limit(slots)
        .unwrap()
}

fn finish_one_pixel_recipe(host: &mut RetainedHost, id: u64, pixels: [u8; 4]) -> RgbaImage {
    let image = RgbaImage {
        viewport: worldrunner_render_scene::Viewport {
            width: 1,
            height: 1,
        },
        pixels: pixels.to_vec(),
    };
    let frame = 9 + id;
    let completion = CaptureCompletion {
        frame,
        time: std::time::Duration::from_millis(150),
        scene: submitted_scene(),
        temporal_history_reset: crate::TemporalHistoryReset::CameraCut,
    };
    assert_eq!(
        host.render.captures.waiting.pop_front(),
        Some((id, 0, false))
    );
    host.render.captures.complete_recipe(
        id,
        &completion,
        crate::RetainedCaptureSample {
            frame,
            ordinal: 0,
            renderer_generation: 0,
            scene_submission: 12 + id,
            submission: 12 + id,
        },
        RetainedCaptureProducts {
            srgb8: Some(image.clone()),
            ..Default::default()
        },
    );
    image
}

fn assert_recipe_event(host: &mut RetainedHost, id: u64, image: &RgbaImage) {
    assert!(matches!(
        host.take_capture_event(),
        Some(RetainedEvent::Capture {
            id: actual,
            generation: 0,
            outcome: RetainedCaptureOutcome::RecipeCompleted { products, .. },
        }) if actual == id && products.srgb8.as_ref() == Some(image)
    ));
}

#[test]
fn completed_recipe_stays_charged_until_main_delivers_the_image() {
    // One Srgb8 pixel uses two padded rows and four decoded bytes.
    let pool = 2 * 256 + 4;
    let mut host = fixed_capture_pool_host(pool, 2);
    let id = host.request_capture_recipe(0, route_recipe(1)).unwrap();
    assert_eq!(id, 0);
    let refused = Err(CaptureRequestError::RecipeBudget {
        required: pool * 2,
        limit: pool,
    });
    assert_eq!(host.request_capture_recipe(0, route_recipe(1)), refused);
    let image = finish_one_pixel_recipe(&mut host, id, [17, 34, 51, 255]);
    assert_eq!(host.request_capture_recipe(0, route_recipe(1)), refused);

    host.apply_render_effects();
    assert_eq!(host.capture_events.len(), 1);
    assert!(host.capture_pending());
    assert!(!host.capture_waiting());
    assert_eq!(host.request_capture_recipe(0, route_recipe(1)), refused);
    assert_recipe_event(&mut host, 0, &image);
    assert!(!host.capture_pending());
    assert_eq!(host.request_capture_recipe(0, route_recipe(1)), Ok(1));
}

#[test]
fn execution_resize_counts_frozen_and_undelivered_recipe_reservations() {
    let mut host = fixed_capture_pool_host(1032, 2);
    let a = host.request_capture_recipe(0, route_recipe(1)).unwrap();
    let b = host.request_capture_recipe(0, route_recipe(1)).unwrap();
    assert_eq!(host.render.captures.reservations[&a], 516);
    assert_eq!(host.render.captures.reservations[&b], 516);
    let image = finish_one_pixel_recipe(&mut host, a, [17, 34, 51, 255]);
    host.apply_render_effects();
    assert_eq!(
        host.render
            .captures
            .resize_reservation(b, [1, 2], host.capture_pool),
        Err(CaptureRequestError::RecipeBudget {
            required: 1548,
            limit: 1032,
        })
    );
    assert_eq!(host.render.captures.reservations[&b], 516);
    assert_recipe_event(&mut host, a, &image);
    assert_eq!(
        host.render
            .captures
            .resize_reservation(b, [1, 2], host.capture_pool),
        Ok(())
    );
    assert_eq!(host.render.captures.reservations[&b], 1032);
}

#[test]
fn partial_delivery_releases_only_the_delivered_recipe_reservation() {
    let mut host = fixed_capture_pool_host(1032, 3);
    let first = host.request_capture_recipe(0, route_recipe(1)).unwrap();
    let second = host.request_capture_recipe(0, route_recipe(1)).unwrap();
    assert_eq!((first, second), (0, 1));
    let first_image = finish_one_pixel_recipe(&mut host, first, [10, 20, 30, 255]);
    let second_image = finish_one_pixel_recipe(&mut host, second, [40, 50, 60, 255]);
    host.apply_render_effects();

    assert_eq!(host.capture_events.len(), 2);
    assert_recipe_event(&mut host, first, &first_image);
    let third = host.request_capture_recipe(0, route_recipe(1)).unwrap();
    assert_eq!(third, 2);
    assert_eq!(host.capture_events.len(), 1);
    assert_eq!(host.render.captures.reservations[&third], 516);
    assert_eq!(
        host.request_capture_recipe(0, route_recipe(1)),
        Err(CaptureRequestError::RecipeBudget {
            required: 1548,
            limit: 1032,
        })
    );

    assert_recipe_event(&mut host, second, &second_image);
    assert_eq!(host.request_capture_recipe(0, route_recipe(1)), Ok(3));
}

#[test]
fn derived_pool_holds_the_frozen_extent_until_delivery() {
    let mut options = crate::tests::options();
    options.size = [1, 1];
    options.capture_pool = crate::CapturePoolPolicy::Derived {
        max_extent: [1, 2],
        recipes: vec![route_recipe(1)],
        granularity_bytes: 1,
        headroom_bytes: 516,
        cap_bytes: None,
    };
    let mut host = RetainedHost::new(crate::tests::scene(false), options)
        .unwrap()
        .with_capture_limit(3)
        .unwrap();
    assert_eq!(host.capture_pool, 1548);
    // A and B each shrink from the maximum extent to one pixel at execution.
    let a = host.request_capture_recipe(0, route_recipe(1)).unwrap();
    assert_eq!(a, 0);
    assert_eq!(host.render.captures.reservations[&a], 1032);
    assert_eq!(
        host.render
            .captures
            .resize_reservation(a, [1, 1], host.capture_pool),
        Ok(())
    );
    assert_eq!(host.render.captures.reservations[&a], 516);

    let a_image = finish_one_pixel_recipe(&mut host, a, [17, 34, 51, 255]);
    host.apply_render_effects();
    assert_eq!(host.capture_events.len(), 1);
    assert!(host.capture_pending());
    assert!(!host.capture_waiting());

    // B needs all 1,032 bytes left beside the undelivered image.
    let b = host.request_capture_recipe(0, route_recipe(1)).unwrap();
    assert_eq!(b, 1);
    assert_eq!(host.render.captures.reservations[&b], 1032);
    assert_eq!(
        host.render
            .captures
            .resize_reservation(b, [1, 1], host.capture_pool),
        Ok(())
    );
    assert_eq!(host.render.captures.reservations[&b], 516);

    // C fits at its current size, but its queued maximum needs another row.
    assert_eq!(
        host.request_capture_recipe(0, route_recipe(1)),
        Err(CaptureRequestError::RecipeBudget {
            required: 2064,
            limit: 1548,
        })
    );
    assert_recipe_event(&mut host, a, &a_image);
    assert_eq!(host.request_capture_recipe(0, route_recipe(1)), Ok(2));
    assert_eq!(host.render.captures.reservations[&b], 516);
    assert_eq!(host.render.captures.reservations[&2], 1032);
}

#[test]
fn returned_image_remains_charged_until_main_applies_and_delivers_it() {
    let mut host = fixed_capture_pool_host(1032, 2);
    let a = host.request_capture_recipe(0, route_recipe(1)).unwrap();
    let b = host.request_capture_recipe(0, route_recipe(1)).unwrap();
    assert_eq!((a, b), (0, 1));
    let image = finish_one_pixel_recipe(&mut host, a, [17, 34, 51, 255]);
    let returns = host.render.take_returns();

    // A is in the return packet. B was already queued when the renderer handed A off.
    assert!(host.capture_events.is_empty());
    assert!(host.render.captures.events.is_empty());
    assert_eq!(host.render.captures.waiting.front(), Some(&(b, 0, false)));
    assert_eq!(host.render.captures.reservations[&b], 516);
    assert_eq!(
        host.render
            .captures
            .resize_reservation(b, [1, 2], host.capture_pool),
        Err(CaptureRequestError::RecipeBudget {
            required: 1548,
            limit: 1032,
        })
    );
    assert_eq!(host.render.captures.reservations[&b], 516);

    host.apply_returns(returns);
    assert_eq!(host.capture_events.len(), 1);
    assert_recipe_event(&mut host, a, &image);
    assert_eq!(
        host.render
            .captures
            .resize_reservation(b, [1, 2], host.capture_pool),
        Ok(())
    );
    assert_eq!(host.render.captures.reservations[&b], 1032);
}

#[derive(Debug, PartialEq)]
struct RecordedDelivery {
    id: u64,
    generation: u64,
    image: Option<RgbaImage>,
    record: Option<RgbaImage>,
    record_taken_twice: bool,
}

struct FailingFirstDriver {
    delivered: std::rc::Rc<std::cell::RefCell<Vec<RecordedDelivery>>>,
    shutdown: std::rc::Rc<std::cell::RefCell<Vec<u64>>>,
    fail_first: bool,
}

impl crate::RetainedDriver for FailingFirstDriver {
    fn update(
        &mut self,
        _host: &mut RetainedHost,
        _tick: &crate::RetainedTick,
    ) -> Result<(), String> {
        Ok(())
    }

    fn event(
        &mut self,
        host: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        let RetainedEvent::Capture {
            id,
            generation,
            outcome,
        } = event
        else {
            return Ok(());
        };
        if matches!(outcome, RetainedCaptureOutcome::Cancelled) {
            if let Ok(mut shutdown) = self.shutdown.try_borrow_mut() {
                shutdown.push(*id);
            }
            return Ok(());
        }
        let RetainedCaptureOutcome::RecipeCompleted { products, .. } = outcome else {
            return Ok(());
        };
        let record = host
            .take_capture_record(*id)
            .and_then(|record| record.downcast::<RgbaImage>().ok())
            .map(|record| *record);
        let record_taken_twice = host.take_capture_record(*id).is_some();
        if let Ok(mut delivered) = self.delivered.try_borrow_mut() {
            delivered.push(RecordedDelivery {
                id: *id,
                generation: *generation,
                image: products.srgb8.clone(),
                record,
                record_taken_twice,
            });
        }
        if self.fail_first {
            self.fail_first = false;
            return Err("first delivery failed".into());
        }
        Ok(())
    }
}

fn recorded_delivery(id: u64, image: &RgbaImage) -> RecordedDelivery {
    RecordedDelivery {
        id,
        generation: 0,
        image: Some(image.clone()),
        record: Some(image.clone()),
        record_taken_twice: false,
    }
}

fn request_one_recipe(host: &mut RetainedHost) -> u64 {
    host.request_capture_recipe(0, route_recipe(1)).unwrap()
}

fn assert_recipe_budget_refused(host: &mut RetainedHost) {
    assert_eq!(
        host.request_capture_recipe(0, route_recipe(1)),
        Err(CaptureRequestError::RecipeBudget {
            required: 1548,
            limit: 1032,
        })
    );
}

#[test]
fn session_callback_error_preserves_later_charge_and_delivery_releases_once() {
    use std::{cell::RefCell, rc::Rc};

    let mut host = fixed_capture_pool_host(1032, 4);
    let first = request_one_recipe(&mut host);
    let second = request_one_recipe(&mut host);
    assert_eq!((first, second), (0, 1));
    let first_image = finish_one_pixel_recipe(&mut host, first, [10, 20, 30, 255]);
    host.render
        .captures
        .set_last_record(Some(Box::new(first_image.clone())));
    let second_image = finish_one_pixel_recipe(&mut host, second, [40, 50, 60, 255]);
    host.render
        .captures
        .set_last_record(Some(Box::new(second_image.clone())));
    host.apply_render_effects();

    assert_eq!(host.capture_events.len(), 2);
    let delivered = Rc::new(RefCell::new(Vec::new()));
    let shutdown = Rc::new(RefCell::new(Vec::new()));
    let mut driver = FailingFirstDriver {
        delivered: delivered.clone(),
        shutdown: shutdown.clone(),
        fail_first: true,
    };
    let mut session = crate::retained::Session::new(host, &mut driver);
    assert!(matches!(
        session.notifications(),
        Err(crate::ViewerError::Driver(error)) if error == "first delivery failed"
    ));
    assert_eq!(
        *delivered.borrow(),
        vec![recorded_delivery(first, &first_image)]
    );
    assert!(shutdown.borrow().is_empty());
    assert_eq!(session.host.capture_events.len(), 1);
    assert_eq!(session.host.capture_counts.undelivered, 1);

    let third = request_one_recipe(&mut session.host);
    assert_eq!(third, 2);
    assert_recipe_budget_refused(&mut session.host);
    session.notifications().unwrap();
    assert_eq!(
        *delivered.borrow(),
        vec![
            recorded_delivery(first, &first_image),
            recorded_delivery(second, &second_image),
        ]
    );
    assert!(session.host.capture_events.is_empty());
    assert_eq!(session.host.capture_counts.undelivered, 1);

    let fourth = request_one_recipe(&mut session.host);
    assert_eq!(fourth, 3);
    assert_recipe_budget_refused(&mut session.host);
    drop(session);
    assert_eq!(*shutdown.borrow(), vec![third, fourth]);
}
