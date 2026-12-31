use super::{Driver, host};
use crate::{RetainedCaptureOutcome, RetainedEvent};

fn refusal_count(events: &std::cell::RefCell<Vec<RetainedEvent>>) -> usize {
    events
        .borrow()
        .iter()
        .filter(|event| matches!(event, RetainedEvent::FrameRefused { .. }))
        .count()
}

pub(super) fn two_sample_recipe() -> crate::RetainedCaptureRecipe {
    crate::RetainedCaptureRecipe::new(
        1,
        2,
        crate::CaptureJitter::None,
        false,
        vec![crate::CaptureOutput::Srgb8],
        4 * 1024 * 1024,
    )
    .unwrap()
}

#[test]
fn late_capture_refusal_keeps_the_request_pending_for_retry() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();

    let request = run.host_mut().request_capture(0).unwrap();
    let census = run.with_renderer(|renderer| renderer.census_for_test().clone());
    let before = census.snapshot();
    census.set_capacity(u64::try_from(before.total()).unwrap() + 1);

    assert!(!run.frame_settled().unwrap());
    assert!(!run.is_closed());
    assert_eq!(census.snapshot(), before);
    assert_eq!(refusal_count(&events), 1);
    assert!(!capture_was_reported(&events, request));

    assert!(!run.frame_settled().unwrap());
    assert!(!run.is_closed());
    assert_eq!(refusal_count(&events), 1);
    assert!(!capture_was_reported(&events, request));

    census.set_capacity(u64::MAX);
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    run.poll_settled().unwrap();
    assert!(events.borrow().iter().any(|event| matches!(event,
        RetainedEvent::Capture { id, outcome: RetainedCaptureOutcome::Completed { .. }, .. }
            if *id == request)));
    run.shutdown().unwrap();
}

fn add_instances(
    run: &mut crate::WindowlessRetained<'_>,
    existing: worldrunner_render_plan::SceneObject,
) {
    let edits = (0..64)
        .map(|index| crate::SceneObjectEdit::Add {
            id: crate::ObjectId(10_000 + index),
            object: existing,
        })
        .collect();
    run.host_mut()
        .apply(crate::RetainedUpdate::Objects(edits))
        .unwrap();
}

#[test]
fn late_instance_growth_refusal_keeps_the_run_open_for_retry() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    let existing = run.host().objects().next().unwrap().1;
    let census = run.with_renderer(|renderer| renderer.census_for_test().clone());
    let before = census.snapshot();
    census.set_capacity(u64::try_from(before.total()).unwrap() + 1);
    add_instances(&mut run, existing);

    for _ in 0..2 {
        assert!(!run.frame_settled().unwrap());
        assert!(!run.is_closed());
        assert_eq!(refusal_count(&events), 1);
        assert_eq!(census.snapshot(), before);
    }
    census.set_capacity(u64::MAX);
    assert!(run.frame_settled().unwrap());
    assert!(!run.is_closed());
    assert_eq!(
        run.host().published_generation(),
        run.host().accepted_generation()
    );
    run.shutdown().unwrap();
}

#[test]
fn late_offscreen_frame_refusal_keeps_offscreen_work_pending_for_retry() {
    use crate::{OffscreenOutcome, renderer::retained_tests::offscreen::clearing_operations};
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut gpu = crate::SharedGpu::headless_for_test();
    let (device, authority) = gpu
        .device(
            &crate::tests::options(),
            &worldrunner_render_gpu::device::DeviceRequirements::default(),
        )
        .unwrap();
    let (operations, image, _runtime) = clearing_operations(&device, &authority);
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, Some(gpu))
        .unwrap();
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    let existing = run.host().objects().next().unwrap().1;
    let census = run.with_renderer(|renderer| renderer.census_for_test().clone());
    let before = census.snapshot();
    census.set_capacity(u64::try_from(before.total()).unwrap() + 1);
    let receipt = run.host_mut().offer_program_entries(operations);
    add_instances(&mut run, existing);

    for _ in 0..2 {
        assert!(!run.frame_settled().unwrap());
        assert!(!run.is_closed());
        assert!(matches!(receipt.outcome(), OffscreenOutcome::Pending));
        assert_eq!(refusal_count(&events), 1);
    }
    census.set_capacity(u64::MAX);
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    assert!(matches!(receipt.outcome(), OffscreenOutcome::Enqueued(_)));
    assert_eq!(&image.bytes(&device)[..4], &[255, 255, 0, 255]);
    run.shutdown().unwrap();
}

#[test]
fn late_accumulated_recipe_refusal_keeps_the_recipe_pending_for_retry() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    let request = run
        .host_mut()
        .request_capture_recipe(0, two_sample_recipe())
        .unwrap();
    let census = run.with_renderer(|renderer| renderer.census_for_test().clone());
    let before = census.snapshot();
    census.set_capacity(u64::try_from(before.total()).unwrap() + 1);
    for _ in 0..2 {
        assert!(!run.frame_settled().unwrap());
        assert!(!run.is_closed());
        assert_eq!(refusal_count(&events), 1);
        assert!(!capture_was_reported(&events, request));
    }
    census.set_capacity(u64::MAX);
    for _ in 0..10 {
        if capture_was_reported(&events, request) {
            break;
        }
        let _ = run.frame_settled();
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
    }
    assert!(events.borrow().iter().any(|event| matches!(event,
        RetainedEvent::Capture { id, outcome: RetainedCaptureOutcome::RecipeCompleted { .. }, .. }
            if *id == request)));
    run.shutdown().unwrap();
}

#[test]
fn late_recipe_offscreen_refusal_keeps_packet_and_receipt_pending_for_retry() {
    use crate::{OffscreenOutcome, renderer::retained_tests::offscreen::clearing_operations};
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut gpu = crate::SharedGpu::headless_for_test();
    let (device, authority) = gpu
        .device(
            &crate::tests::options(),
            &worldrunner_render_gpu::device::DeviceRequirements::default(),
        )
        .unwrap();
    let (operations, image, _runtime) = clearing_operations(&device, &authority);
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, Some(gpu))
        .unwrap();
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    let receipt = run.host_mut().offer_program_entries(operations);
    let request = run
        .host_mut()
        .request_capture_recipe(0, two_sample_recipe())
        .unwrap();
    let census = run.with_renderer(|renderer| renderer.census_for_test().clone());
    let before = census.snapshot();
    census.set_capacity(u64::try_from(before.total()).unwrap() + 1);

    assert!(!run.frame_settled().unwrap());
    assert!(!run.is_closed());
    assert!(matches!(receipt.outcome(), OffscreenOutcome::Pending));
    assert_eq!(refusal_count(&events), 1);
    assert!(!capture_was_reported(&events, request));

    census.set_capacity(u64::MAX);
    for _ in 0..10 {
        if capture_was_reported(&events, request) {
            break;
        }
        let _ = run.frame_settled();
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
    }
    assert!(matches!(receipt.outcome(), OffscreenOutcome::Enqueued(_)));
    assert!(events.borrow().iter().any(|event| matches!(event,
        RetainedEvent::Capture { id, outcome: RetainedCaptureOutcome::RecipeCompleted { .. }, .. }
            if *id == request)));
    assert_eq!(&image.bytes(&device)[..4], &[255, 255, 0, 255]);
    run.shutdown().unwrap();
}

#[test]
fn late_non_capacity_error_still_closes_the_run() {
    use crate::renderer::retained_tests::offscreen::clearing_operations;
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut gpu = crate::SharedGpu::headless_for_test();
    let (device, authority) = gpu
        .device(
            &crate::tests::options(),
            &worldrunner_render_gpu::device::DeviceRequirements::default(),
        )
        .unwrap();
    let (operations, _image, _runtime) = clearing_operations(&device, &authority);
    let mut run = host(crate::renderer::retained_tests::source())
        .windowless(&mut driver, None)
        .unwrap();
    assert!(run.frame_settled().unwrap());
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    run.host_mut().offer_program_entries(operations);
    assert!(run.frame_settled().is_err());
    assert!(run.is_closed());
    assert_eq!(refusal_count(&events), 0);
}

fn capture_was_reported(events: &std::cell::RefCell<Vec<RetainedEvent>>, request: u64) -> bool {
    events.borrow().iter().any(|event| {
        matches!(event,
        RetainedEvent::Capture { id, .. } if *id == request)
    })
}
