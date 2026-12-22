//! What `WindowlessRetained::frame` returns: one true per drawn frame, and none for refused calls
//! or the samples of an accumulated capture.

use super::game_screen::{scene, shared};
use super::render_thread::{DEADLINE, HELD, delivered_frames};
use super::{Driver, host};
use crate::RetainedEvent;
use crate::render_thread::gate::Gate;
use std::cell::RefCell;
use std::time::{Duration, Instant};
use worldrunner_render_gpu::flight::AdmissionError;

const ADMISSION_CALLS: usize = 50;

fn recipe() -> crate::RetainedCaptureRecipe {
    crate::RetainedCaptureRecipe::new(
        2,
        8,
        crate::CaptureJitter::Halton23,
        true,
        vec![crate::CaptureOutput::Srgb8],
        4 * 1024 * 1024,
    )
    .unwrap()
}

fn plain_recipe() -> crate::RetainedCaptureRecipe {
    crate::RetainedCaptureRecipe::new(
        1,
        1,
        crate::CaptureJitter::None,
        false,
        vec![crate::CaptureOutput::Srgb8],
        4 * 1024 * 1024,
    )
    .unwrap()
}

type MakeRecipe = fn() -> crate::RetainedCaptureRecipe;

#[derive(Default)]
struct CaptureOnUpdate {
    events: std::rc::Rc<RefCell<Vec<RetainedEvent>>>,
    pending: std::rc::Rc<std::cell::Cell<Option<MakeRecipe>>>,
    requested: std::rc::Rc<std::cell::Cell<Option<u64>>>,
}

impl crate::RetainedDriver for CaptureOnUpdate {
    fn update(
        &mut self,
        host: &mut crate::RetainedHost,
        _: &crate::RetainedTick,
    ) -> Result<(), String> {
        if let Some(make) = self.pending.take() {
            let id = host
                .request_capture_recipe(host.ready_generation(), make())
                .map_err(|error| error.to_string())?;
            self.requested.set(Some(id));
        }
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

/// The frame a completed recipe capture was drawn in, once its receipt has arrived.
fn recipe_frame(events: &RefCell<Vec<RetainedEvent>>, wanted: Option<u64>) -> Option<u64> {
    events.borrow().iter().find_map(|event| match event {
        RetainedEvent::Capture {
            id,
            outcome: crate::RetainedCaptureOutcome::RecipeCompleted { frame, .. },
            ..
        } if Some(*id) == wanted => Some(*frame),
        _ => None,
    })
}

/// Calls `frame` until it has reported every delivered draw, starting from `reported`.
fn report_remaining_draws(
    run: &mut crate::WindowlessRetained<'_>,
    events: &RefCell<Vec<RetainedEvent>>,
    mut reported: usize,
) {
    let deadline = Instant::now() + DEADLINE;
    while reported != delivered_frames(events).len() {
        reported += usize::from(run.frame().unwrap());
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "draw reports did not catch up");
        std::thread::yield_now();
    }
}

#[test]
fn frame_refuses_work_when_every_flight_slot_is_held() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let admissions = run.with_renderer(|renderer| {
        let flight = renderer.flight().clone();
        let mut admissions = Vec::new();
        loop {
            match flight.try_acquire() {
                Ok(admission) => admissions.push(admission),
                Err(AdmissionError::WouldBlock) => break,
                Err(error) => panic!("flight admission failed: {error}"),
            }
        }
        admissions
    });
    let mut reported = 0;
    for _ in 0..ADMISSION_CALLS {
        let started = Instant::now();
        reported += usize::from(run.frame().unwrap());
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "frame blocked while flight slots were held"
        );
        assert_eq!(reported, 0, "undrawn frames must not count as drawn");
        run.poll().unwrap();
    }
    assert_eq!(reported, 0, "undrawn frames must not count as drawn");
    drop(admissions);
    assert!(run.frame_settled().unwrap(), "released slot draws a frame");
    report_remaining_draws(&mut run, &events, 1);
    run.shutdown().unwrap();
}

#[test]
fn repeated_frames_do_not_block_or_update_without_room() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let ticks = driver.ticks.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    gate.open_after(HELD);
    let mut reported = 0;
    for _ in 0..ADMISSION_CALLS {
        let started = Instant::now();
        reported += usize::from(run.frame().unwrap());
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "frame call blocked"
        );
        run.poll().unwrap();
    }
    assert!(ticks.get() <= 3, "only available slots admitted updates");
    gate.open();
    run.poll_settled().unwrap();
    report_remaining_draws(&mut run, &events, reported);
    run.shutdown().unwrap();
}

#[test]
fn frame_reports_completed_work_once_including_work_returned_by_poll() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    gate.open_after(HELD);
    let sent = run.frame().unwrap();
    assert!(
        delivered_frames(&events).is_empty(),
        "the frame is still held"
    );
    assert!(!sent, "a held frame must not count as drawn");
    gate.open();
    run.poll_settled().unwrap();
    assert_eq!(delivered_frames(&events).len(), 1, "one frame was drawn");
    let mut reported = 0;
    for call in 0..ADMISSION_CALLS {
        let drawn = run.frame().unwrap();
        assert!(
            drawn || call != 0,
            "frame reports the draw returned by poll"
        );
        reported += usize::from(drawn);
        assert!(
            reported <= delivered_frames(&events).len(),
            "a draw was reported twice"
        );
        run.poll().unwrap();
    }
    report_remaining_draws(&mut run, &events, reported);
    run.shutdown().unwrap();
}

#[test]
fn accumulated_capture_returns_its_sample_without_polling() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    run.host_mut().request_capture_recipe(0, recipe()).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    gate.open_after(HELD);
    let deadline = Instant::now() + DEADLINE;
    let returned = loop {
        let drawn = run.frame().unwrap();
        if run.submitted_recipe_sample().is_some() {
            break drawn;
        }
        assert!(
            Instant::now() < deadline,
            "capture sample was not submitted"
        );
        std::thread::yield_now();
    };
    assert!(!returned, "capture submission returns false");
    assert_eq!(run.submitted_recipe_sample(), Some(0));
    gate.open();
    run.shutdown().unwrap();
}

#[test]
fn accumulated_capture_finishes_prior_draw_before_submitting_its_sample() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    gate.open_after(HELD);
    let _ = run.frame().unwrap();
    gate.wait_for_arrivals(1);
    run.host_mut().request_capture_recipe(0, recipe()).unwrap();
    gate.open();
    let mut reported = 0;
    let deadline = Instant::now() + DEADLINE;
    let capture_result = loop {
        let drawn = run.frame().unwrap();
        reported += usize::from(drawn);
        if run.submitted_recipe_sample().is_some() {
            break drawn;
        }
        assert!(
            Instant::now() < deadline,
            "capture sample was not submitted"
        );
        std::thread::yield_now();
    };
    assert!(!capture_result, "capture submission returns false");
    assert!(
        run.submitted_recipe_sample()
            .is_some_and(|sample| sample > 0)
    );
    assert!(
        !delivered_frames(&events).is_empty(),
        "the earlier draw is delivered before the sample returns"
    );
    report_remaining_draws(&mut run, &events, reported);
    run.shutdown().unwrap();
}

#[test]
fn capture_requested_by_update_waits_for_earlier_draw_and_reports_it_next() {
    let (gpu, _device, _authority) = shared();
    let mut driver = CaptureOnUpdate::default();
    let pending = driver.pending.clone();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    gate.open_after(HELD);
    let _ = run.frame().unwrap();
    gate.wait_for_arrivals(1);
    pending.set(Some(recipe as MakeRecipe));
    gate.open();
    let mut reported = 0;
    let deadline = Instant::now() + DEADLINE;
    let capture = loop {
        let drawn = run.frame().unwrap();
        reported += usize::from(drawn);
        if run.submitted_recipe_sample().is_some() {
            break (drawn, run.submitted_recipe_sample());
        }
        assert!(
            Instant::now() < deadline,
            "update-requested capture not submitted"
        );
        std::thread::yield_now();
    };
    assert!(matches!(capture, (false, Some(sample)) if sample > 0));
    report_remaining_draws(&mut run, &events, reported);
    run.shutdown().unwrap();
}

#[test]
fn capture_pump_counts_drawn_frames_until_it_receives_a_sample() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    run.host_mut().request_capture_recipe(0, recipe()).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    gate.open_after(HELD);
    let mut reported = 0;
    let mut sample = None;
    let mut received = false;
    let deadline = Instant::now() + DEADLINE;
    while !received {
        if run.frame().unwrap() {
            reported += 1;
        }
        if run.submitted_recipe_sample().is_some() {
            sample = run.submitted_recipe_sample();
        }
        run.poll().unwrap();
        received = events.borrow().iter().any(|event| {
            matches!(
                event,
                RetainedEvent::Capture {
                    outcome: crate::RetainedCaptureOutcome::RecipeCompleted { .. },
                    ..
                }
            )
        });
        assert!(Instant::now() < deadline, "capture receipt did not arrive");
        std::thread::yield_now();
    }
    assert!(sample.is_some(), "capture pump reached a sample");
    assert_eq!(
        reported,
        delivered_frames(&events).len(),
        "pump count matches delivered draws"
    );
    assert!(received, "capture receipt arrived after its sample");
    run.shutdown().unwrap();
}

#[test]
fn plain_capture_delivers_its_frame_inside_the_returning_frame_call() {
    let (gpu, _device, _authority) = shared();
    let mut driver = CaptureOnUpdate::default();
    driver.pending.set(Some(plain_recipe as MakeRecipe));
    let (events, requested) = (driver.events.clone(), driver.requested.clone());
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    gate.open_after(HELD);
    let deadline = Instant::now() + DEADLINE;
    while recipe_frame(&events, requested.get()).is_none() {
        let before = delivered_frames(&events).len();
        let drawn = run.frame().unwrap();
        let after_frame = delivered_frames(&events).len();
        if requested.get().is_some() {
            assert_eq!(
                after_frame - before,
                usize::from(drawn),
                "frame() reports the draw it delivered"
            );
        }
        run.poll().unwrap();
        if requested.get().is_some() {
            assert_eq!(
                delivered_frames(&events).len(),
                after_frame,
                "a draw arrived outside frame() while a capture was outstanding"
            );
        }
        assert!(
            Instant::now() < deadline,
            "plain capture receipt did not arrive"
        );
        std::thread::yield_now();
    }
    run.shutdown().unwrap();
}

#[derive(Debug, PartialEq)]
enum Step {
    Update,
    Drawn(u64),
}

#[derive(Default)]
struct StepDriver {
    steps: std::rc::Rc<RefCell<Vec<Step>>>,
    events: std::rc::Rc<RefCell<Vec<RetainedEvent>>>,
}

impl crate::RetainedDriver for StepDriver {
    fn update(
        &mut self,
        _: &mut crate::RetainedHost,
        _: &crate::RetainedTick,
    ) -> Result<(), String> {
        self.steps.borrow_mut().push(Step::Update);
        Ok(())
    }

    fn event(
        &mut self,
        _: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if let RetainedEvent::Presented { frame } | RetainedEvent::RenderedOffscreen { frame } =
            event
        {
            self.steps.borrow_mut().push(Step::Drawn(*frame));
        }
        self.events.borrow_mut().push(event.clone());
        Ok(())
    }
}

// A frame is sent only after its update, so an update between the captured frame's own update
// and its event means the next frame could already draw.
#[test]
fn a_captured_frame_is_delivered_before_the_next_update() {
    let (gpu, _device, _authority) = shared();
    let mut driver = StepDriver::default();
    let (steps, events) = (driver.steps.clone(), driver.events.clone());
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let id = run
        .host_mut()
        .request_capture_recipe(0, plain_recipe())
        .unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    gate.open_after(HELD);
    let deadline = Instant::now() + DEADLINE;
    while recipe_frame(&events, Some(id)).is_none() {
        run.frame().unwrap();
        run.poll().unwrap();
        assert!(
            Instant::now() < deadline,
            "plain capture receipt did not arrive"
        );
        std::thread::yield_now();
    }
    let captured = recipe_frame(&events, Some(id)).unwrap();
    let steps = steps.borrow();
    let drawn = steps
        .iter()
        .position(|step| *step == Step::Drawn(captured))
        .expect("the captured frame's event");
    let updates = steps[..drawn]
        .iter()
        .rev()
        .take_while(|step| **step == Step::Update)
        .count();
    assert_eq!(
        updates, 1,
        "updates before the captured frame's event: {steps:?}"
    );
    drop(steps);
    run.shutdown().unwrap();
}

#[test]
fn frames_drawn_around_an_accumulated_capture_are_each_reported_once() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let id = run.host_mut().request_capture_recipe(0, recipe()).unwrap();
    let mut reported = 0;
    let mut after_capture = 0;
    let deadline = Instant::now() + DEADLINE;
    while after_capture < 3 || reported != delivered_frames(&events).len() {
        let captured = recipe_frame(&events, Some(id)).is_some();
        let drawn = run.frame().unwrap();
        reported += usize::from(drawn);
        after_capture += usize::from(drawn && captured);
        assert!(
            reported <= delivered_frames(&events).len(),
            "more draws reported than delivered"
        );
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "draw reports did not catch up");
        std::thread::yield_now();
    }
    run.shutdown().unwrap();
}

#[derive(Default)]
struct ExitOnDraw {
    drawn: std::rc::Rc<std::cell::Cell<usize>>,
    late_updates: std::rc::Rc<std::cell::Cell<usize>>,
}

impl crate::RetainedDriver for ExitOnDraw {
    fn update(
        &mut self,
        _: &mut crate::RetainedHost,
        _: &crate::RetainedTick,
    ) -> Result<(), String> {
        if self.drawn.get() != 0 {
            self.late_updates.set(self.late_updates.get() + 1);
        }
        Ok(())
    }

    fn event(
        &mut self,
        host: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if let RetainedEvent::Presented { .. } | RetainedEvent::RenderedOffscreen { .. } = event {
            self.drawn.set(self.drawn.get() + 1);
            host.request_exit();
        }
        Ok(())
    }
}

#[test]
fn frame_reports_the_draw_whose_event_requests_exit() {
    let (gpu, _device, _authority) = shared();
    let mut driver = ExitOnDraw::default();
    let (delivered, late_updates) = (driver.drawn.clone(), driver.late_updates.clone());
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    gate.open_after(HELD);
    let deadline = Instant::now() + DEADLINE;
    loop {
        let drawn = run.frame().unwrap();
        assert_eq!(drawn, delivered.get() != 0, "true means a delivered draw");
        assert_eq!(run.is_closed(), drawn, "the delivering call ends the run");
        if drawn {
            break;
        }
        assert!(Instant::now() < deadline, "no draw was delivered");
        std::thread::yield_now();
    }
    assert_eq!(late_updates.get(), 0, "no update follows the exit request");
}

#[test]
fn poll_settled_returns_closed_when_its_first_poll_delivers_exit() {
    let (gpu, _device, _authority) = shared();
    let mut driver = ExitOnDraw::default();
    let delivered = driver.drawn.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    assert!(!run.frame().unwrap(), "the gated draw is not delivered yet");
    gate.wait_for_arrivals(1);
    gate.open();
    run.with_renderer(|_| ());
    let result = run.poll_settled();
    assert!(
        matches!(result, Ok(false)),
        "poll_settled reports the delivered exit: {result:?}"
    );
    assert!(run.is_closed(), "the first poll closes the session");
    assert_eq!(delivered.get(), 1, "the first poll delivered the draw");
}

#[test]
fn poll_settled_errors_when_the_session_was_already_closed() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    run.shutdown().unwrap();
    assert!(
        matches!(run.poll_settled(), Err(crate::ViewerError::Driver(message)) if message == "windowless host is closed"),
        "poll_settled must reject a session closed before the call"
    );
}
