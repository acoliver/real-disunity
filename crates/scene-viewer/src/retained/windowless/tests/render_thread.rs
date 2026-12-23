//! The renderer's recording work runs on its own thread, one frame behind the update that
//! produced it. A test-controlled gate holds that work so the rest of the session can be observed
//! while a frame is still being recorded.

#[cfg(feature = "test-support")]
use super::capture_with;
use super::game_screen::{scene, shared};
use super::{Driver, host};
#[cfg(feature = "test-support")]
use crate::RetainedCaptureOutcome;
use crate::render_thread::gate::Gate;
use crate::renderer::retained_tests::offscreen::{clearing_operations, is_cleared};
use crate::{OffscreenOutcome, OffscreenReceipt, RetainedEvent, ViewerError};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Long enough that a frame call which waited for the gate is told apart from one that did not.
pub(super) const HELD: Duration = Duration::from_secs(3);
pub(super) const DEADLINE: Duration = Duration::from_mins(1);

pub(super) fn delivered_frames(events: &RefCell<Vec<RetainedEvent>>) -> Vec<u64> {
    events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            RetainedEvent::Presented { frame } | RetainedEvent::RenderedOffscreen { frame } => {
                Some(*frame)
            }
            _ => None,
        })
        .collect()
}

fn enqueued_serial(receipt: &OffscreenReceipt) -> Option<u64> {
    match receipt.outcome() {
        OffscreenOutcome::Enqueued(ticket) => Some(ticket.submitted().serial()),
        _ => None,
    }
}

fn is_pending(receipt: &OffscreenReceipt) -> bool {
    matches!(receipt.outcome(), OffscreenOutcome::Pending)
}

fn opened(flag: &AtomicBool) -> bool {
    flag.load(Ordering::SeqCst)
}

#[test]
fn update_returns_before_encode_finishes() {
    let (gpu, device, authority) = shared();
    let (operations, image, _runtime) = clearing_operations(&device, &authority);
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    let receipt = run.host_mut().offer_program_entries(operations);
    let flag = gate.open_after(HELD);

    run.frame().unwrap();

    assert!(
        !opened(&flag),
        "the update waited for the render work instead of returning"
    );
    gate.wait_for_arrivals(1);
    assert!(
        delivered_frames(&events).is_empty(),
        "no frame is reported before its render work finished"
    );
    assert!(is_pending(&receipt), "the offer is still waiting to settle");

    gate.open();
    let deadline = Instant::now() + DEADLINE;
    while delivered_frames(&events).is_empty() || enqueued_serial(&receipt).is_none() {
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "the frame never completed");
        std::thread::yield_now();
    }
    run.shutdown().unwrap();
    assert!(is_cleared(&image.bytes(&device)));
}

#[test]
fn packet_n_is_encoded_while_update_n_plus_1_runs() {
    let (gpu, device, authority) = shared();
    let (first, first_image, _first_runtime) = clearing_operations(&device, &authority);
    let (superseded, _image, _second_runtime) = clearing_operations(&device, &authority);
    let (latest, latest_image, _third_runtime) = clearing_operations(&device, &authority);
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    let flag = gate.open_after(HELD);

    run.frame().unwrap();
    gate.wait_for_arrivals(1);
    assert!(!opened(&flag), "update N waited for its own encode");

    // Update N+1 runs while frame N is held in the render thread.
    let taken = run.host_mut().offer_program_entries(first);
    run.frame().unwrap();
    assert!(!opened(&flag), "update N+1 waited for the encode of N");
    let replaced = run.host_mut().offer_program_entries(superseded);
    let newest = run.host_mut().offer_program_entries(latest);
    assert!(
        matches!(replaced.outcome(), OffscreenOutcome::Replaced),
        "an untaken packet settles Replaced when the next one supersedes it"
    );
    assert!(is_pending(&taken), "the packet N+1 carries has not settled");
    assert!(is_pending(&newest));

    gate.open();
    let deadline = Instant::now() + DEADLINE;
    while enqueued_serial(&taken).is_none() || enqueued_serial(&newest).is_none() {
        run.frame().unwrap();
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "the packets never completed");
        std::thread::yield_now();
    }
    assert!(matches!(replaced.outcome(), OffscreenOutcome::Replaced));
    assert!(enqueued_serial(&taken) < enqueued_serial(&newest));
    let frames = delivered_frames(&events);
    assert!(
        frames.windows(2).all(|pair| pair[0] < pair[1]),
        "frames come out in order: {frames:?}"
    );
    run.shutdown().unwrap();
    assert!(is_cleared(&first_image.bytes(&device)));
    assert!(is_cleared(&latest_image.bytes(&device)));
}

#[test]
fn shutdown_with_queued_packet_cancels_receipt_and_joins() {
    let (gpu, device, authority) = shared();
    let (queued, _queued_image, _queued_runtime) = clearing_operations(&device, &authority);
    let (waiting, _waiting_image, _waiting_runtime) = clearing_operations(&device, &authority);
    let mut driver = Driver::default();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    let flag = gate.open_after(HELD);

    run.frame().unwrap();
    gate.wait_for_arrivals(1);
    assert!(!opened(&flag), "update N waited for its own encode");
    let in_queue = run.host_mut().offer_program_entries(queued);
    run.frame().unwrap();
    assert!(!opened(&flag), "update N+1 waited for the encode of N");
    let in_slot = run.host_mut().offer_program_entries(waiting);
    assert!(is_pending(&in_queue) && is_pending(&in_slot));

    let started = Instant::now();
    run.shutdown().unwrap();

    assert!(
        opened(&flag),
        "shutdown returned while the render thread was still running a frame"
    );
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "shutdown did not join promptly"
    );
    assert!(matches!(in_queue.outcome(), OffscreenOutcome::Cancelled));
    assert!(matches!(in_slot.outcome(), OffscreenOutcome::Cancelled));
}

#[test]
fn render_thread_panic_surfaces_as_viewer_error_on_next_call() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    run.panic_in_render_work();

    let first = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run.frame()));
    let first = first.expect("a panic in the render work stays on the render thread");

    let deadline = Instant::now() + Duration::from_secs(30);
    let mut result = first.map(|_| ());
    while result.is_ok() {
        result = run.poll().map(|_| ());
        assert!(Instant::now() < deadline, "the panic never surfaced");
        std::thread::sleep(Duration::from_millis(10));
    }
    match result {
        Err(ViewerError::Driver(message)) => {
            assert!(
                message.contains("render thread"),
                "the error names the render thread: {message}"
            );
        }
        other => panic!("expected a driver error, got {other:?}"),
    }
    assert!(run.is_closed());
}

#[cfg(feature = "test-support")]
#[test]
fn frame_sent_while_observing_records_a_composed_capture_on_the_render_thread() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let generation = run.host().accepted_generation();
    let id = run.host_mut().request_capture(generation).unwrap();
    let observation = crate::entry_observation::observe(|| {
        capture_with(&mut run, &events, |run| {
            run.frame_settled().unwrap();
        });
        assert!(
            events.borrow().iter().any(|event| matches!(
                event,
                RetainedEvent::Capture {
                    id: actual,
                    outcome: RetainedCaptureOutcome::Completed { .. },
                    ..
                } if *actual == id
            )),
            "the capture completes before the observation closes"
        );
    });
    assert!(
        !observation.captures.is_empty(),
        "the frame recorded its composed capture on the render thread"
    );
    run.shutdown().unwrap();

    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let generation = run.host().accepted_generation();
    let id = run.host_mut().request_capture(generation).unwrap();
    capture_with(&mut run, &events, |run| {
        run.frame_settled().unwrap();
    });
    assert!(
        events.borrow().iter().any(|event| matches!(
            event,
            RetainedEvent::Capture {
                id: actual,
                outcome: RetainedCaptureOutcome::Completed { .. },
                ..
            } if *actual == id
        )),
        "the unobserved capture also completes"
    );
    assert!(
        !crate::entry_observation::observing(),
        "no observation is active after the run"
    );
    run.shutdown().unwrap();
}

/// Records delivered events and counts updates, so a test can tell a retry from a new update.
#[derive(Default)]
struct CountingDriver {
    events: Rc<RefCell<Vec<RetainedEvent>>>,
    updates: Rc<Cell<u64>>,
}

impl crate::RetainedDriver for CountingDriver {
    fn update(
        &mut self,
        _: &mut crate::RetainedHost,
        _: &crate::RetainedTick,
    ) -> Result<(), String> {
        self.updates.set(self.updates.get() + 1);
        Ok(())
    }

    fn event(
        &mut self,
        _: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        self.events.borrow_mut().push(event.clone());
        Ok(())
    }
}

#[test]
fn collection_busy_is_distinct_from_retrying_an_undrawn_update() {
    let mut driver = CountingDriver::default();
    let events = driver.events.clone();
    let updates = driver.updates.clone();
    let mut run = host(scene()).windowless(&mut driver, None).unwrap();
    assert!(run.poll().unwrap(), "collection alone can be busy");
    assert!(!run.needs_redraw());
    assert_eq!(updates.get(), 0);

    // Stage an empty extent for just the first packet, leaving the viewer open.
    let extent = run.host().size();
    run.host_mut().size = [0, 0];
    run.frame().unwrap();
    run.host_mut().size = extent;
    let deadline = Instant::now() + DEADLINE;
    while !run.needs_redraw() {
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "no undrawn completion");
        std::thread::yield_now();
    }
    assert!(delivered_frames(&events).is_empty());
    run.resize([0, 0]).unwrap();
    assert!(!run.needs_redraw(), "no retry without a viewport");
    run.resize(extent).unwrap();
    assert!(run.needs_redraw(), "the pending update survives suspension");

    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    let opened_by_timeout = gate.open_after(HELD);
    run.frame().unwrap();
    gate.wait_for_arrivals(1);
    assert!(run.poll().unwrap());
    assert!(!run.needs_redraw(), "the retry is in flight");
    assert!(delivered_frames(&events).is_empty());
    assert!(!opened(&opened_by_timeout));
    gate.open();
    while delivered_frames(&events).is_empty() {
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "retry never presented");
        std::thread::yield_now();
    }
    assert!(!run.needs_redraw());
    assert_eq!(delivered_frames(&events).len(), 1);
    assert_eq!(updates.get(), 1, "the retry must not run another update");
    run.shutdown().unwrap();
}

#[test]
fn closing_an_undrawn_run_disables_retry() {
    let mut driver = Driver::default();
    let mut run = host(scene()).windowless(&mut driver, None).unwrap();
    run.host_mut().size = [0, 0];
    run.frame().unwrap();
    run.settle().unwrap();
    assert!(run.needs_redraw());
    run.shutdown().unwrap();
    assert!(!run.needs_redraw(), "a closed session cannot retry");
}
