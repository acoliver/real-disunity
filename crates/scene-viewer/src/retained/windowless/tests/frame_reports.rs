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

pub(super) fn plain_recipe() -> crate::RetainedCaptureRecipe {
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

/// Takes every free flight slot, so that no frame can be drawn until they are dropped.
fn hold_free_slots(
    flight: &worldrunner_render_gpu::flight::FrameAdmission,
) -> Vec<worldrunner_render_gpu::flight::Admission> {
    let mut admissions = Vec::new();
    loop {
        match flight.try_acquire() {
            Ok(admission) => admissions.push(admission),
            Err(AdmissionError::WouldBlock) => return admissions,
            Err(error) => panic!("flight admission failed: {error}"),
        }
    }
}

/// Waits until every submitted frame has left the GPU, so that all flight slots are free.
fn wait_until_idle(run: &mut crate::WindowlessRetained<'_>) {
    let flight = run.with_renderer(|renderer| renderer.flight().clone());
    let deadline = Instant::now() + DEADLINE;
    while !flight.is_idle() {
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "frames did not leave the GPU");
        std::thread::yield_now();
    }
}

/// Whether the receipt of a completed recipe capture has arrived.
fn capture_delivered(events: &RefCell<Vec<RetainedEvent>>) -> bool {
    events.borrow().iter().any(|event| {
        matches!(
            event,
            RetainedEvent::Capture {
                outcome: crate::RetainedCaptureOutcome::RecipeCompleted { .. },
                ..
            }
        )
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
    let admissions = run.with_renderer(|renderer| hold_free_slots(renderer.flight()));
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

#[test]
fn queued_capture_does_not_report_an_earlier_draw_when_slots_are_full() {
    let (gpu, _device, _authority) = shared();
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    assert!(!run.frame().unwrap(), "held frame is not drawn");
    gate.wait_for_arrivals(1);
    gate.open();
    run.poll_settled().unwrap();
    assert_eq!(delivered_frames(&events).len(), 1);
    wait_until_idle(&mut run);
    let admissions = run.with_renderer(|renderer| hold_free_slots(renderer.flight()));
    run.host_mut()
        .request_capture_recipe(0, plain_recipe())
        .unwrap();
    assert!(
        !run.frame().unwrap(),
        "slot refusal cannot report the earlier draw as the capture"
    );
    drop(admissions);
    let deadline = Instant::now() + DEADLINE;
    let mut reported = 0;
    while !capture_delivered(&events) {
        reported += usize::from(run.frame().unwrap());
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "capture was not delivered");
        std::thread::yield_now();
    }
    report_remaining_draws(&mut run, &events, reported);
    run.shutdown().unwrap();
}

#[derive(Default)]
struct UndrawnCaptureDriver {
    flight: std::rc::Rc<RefCell<Option<worldrunner_render_gpu::flight::FrameAdmission>>>,
    admissions: std::rc::Rc<RefCell<Vec<worldrunner_render_gpu::flight::Admission>>>,
    events: std::rc::Rc<RefCell<Vec<RetainedEvent>>>,
    pending: std::rc::Rc<std::cell::Cell<bool>>,
}

impl crate::RetainedDriver for UndrawnCaptureDriver {
    fn update(
        &mut self,
        host: &mut crate::RetainedHost,
        _: &crate::RetainedTick,
    ) -> Result<(), String> {
        if !self.pending.replace(false) {
            return Ok(());
        }
        let flight = self.flight.borrow().clone().ok_or("flight missing")?;
        self.admissions
            .borrow_mut()
            .extend(hold_free_slots(&flight));
        host.request_capture_recipe(host.ready_generation(), plain_recipe())
            .map_err(|error| error.to_string())?;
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
fn sent_but_undrawn_capture_does_not_report_an_earlier_draw() {
    let (gpu, _device, _authority) = shared();
    let mut driver = UndrawnCaptureDriver::default();
    let admissions = driver.admissions.clone();
    let events = driver.events.clone();
    let pending = driver.pending.clone();
    let flight = driver.flight.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    *flight.borrow_mut() = Some(run.with_renderer(|renderer| renderer.flight().clone()));
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    assert!(!run.frame().unwrap(), "first frame remains held");
    gate.wait_for_arrivals(1);
    gate.open();
    run.poll_settled().unwrap();
    assert_eq!(
        delivered_frames(&events).len(),
        1,
        "earlier draw is delivered"
    );
    wait_until_idle(&mut run);
    pending.set(true);
    let reported_draw = run.frame().unwrap();
    assert_eq!(delivered_frames(&events).len(), 1, "capture is undrawn");
    assert!(!reported_draw, "undrawn capture cannot report earlier draw");
    assert!(
        !admissions.borrow().is_empty(),
        "update held every free slot"
    );
    drop(admissions.borrow_mut().drain(..));
    let deadline = Instant::now() + DEADLINE;
    let mut reported = 0;
    loop {
        let drawn = run.frame().unwrap();
        reported += usize::from(drawn);
        if drawn {
            break;
        }
        assert!(Instant::now() < deadline, "capture draw was not reported");
        std::thread::yield_now();
    }
    while !capture_delivered(&events) {
        run.poll().unwrap();
        assert!(
            Instant::now() < deadline,
            "capture was not delivered by poll"
        );
        std::thread::yield_now();
    }
    assert_eq!(
        delivered_frames(&events).len(),
        2,
        "each draw is delivered once"
    );
    report_remaining_draws(&mut run, &events, reported);
    run.shutdown().unwrap();
}

#[cfg(feature = "test-support")]
#[test]
fn drawn_capture_is_reported_while_its_readback_is_pending() {
    let (gpu, _device, _authority) = shared();
    let mut driver = CaptureOnUpdate::default();
    let events = driver.events.clone();
    let requested = driver.requested.clone();
    driver.pending.set(Some(plain_recipe as MakeRecipe));
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    run.with_renderer(|renderer| renderer.hold_capture_readback(true));
    let gate = Gate::closed();
    run.hold_render_work(gate.clone());
    gate.open_after(HELD);
    let result = run.frame().unwrap();
    assert!(result, "a drawn capture counts while readback is pending");
    assert!(requested.get().is_some(), "capture was requested");
    assert_eq!(recipe_frame(&events, requested.get()), None);
    gate.open();
    run.with_renderer(|renderer| renderer.hold_capture_readback(false));
    let deadline = Instant::now() + DEADLINE;
    while recipe_frame(&events, requested.get()).is_none() {
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "readback completes");
        std::thread::yield_now();
    }
    run.shutdown().unwrap();
}

#[test]
fn update_capture_waits_for_prior_draw_event_before_capture_submission() {
    let (gpu, _device, _authority) = shared();
    let gate = Gate::closed();
    let mut driver = OrderedCaptureDriver {
        gate: Some(gate.clone()),
        ..OrderedCaptureDriver::default()
    };
    let pending = driver.pending.clone();
    let prior_arrivals = driver.prior_arrivals.clone();
    let requested = driver.requested.clone();
    let events = driver.events.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    run.hold_render_work(gate.clone());
    assert!(!run.frame().unwrap(), "earlier frame is held");
    gate.wait_for_arrivals(1);
    pending.set(true);
    gate.open_after(HELD);
    let deadline = Instant::now() + DEADLINE;
    while recipe_frame(&events, requested.get()).is_none() {
        run.frame().unwrap();
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "capture was not received");
        std::thread::yield_now();
    }
    assert_eq!(
        prior_arrivals.get(),
        Some(1),
        "prior event preceded frame N"
    );
    run.shutdown().unwrap();
}

#[derive(Default)]
struct OrderedCaptureDriver {
    events: std::rc::Rc<RefCell<Vec<RetainedEvent>>>,
    pending: std::rc::Rc<std::cell::Cell<bool>>,
    draws: std::rc::Rc<std::cell::Cell<usize>>,
    requested: std::rc::Rc<std::cell::Cell<Option<u64>>>,
    gate: Option<Gate>,
    prior_arrivals: std::rc::Rc<std::cell::Cell<Option<u64>>>,
    exit_on_draw: bool,
}

impl crate::RetainedDriver for OrderedCaptureDriver {
    fn update(
        &mut self,
        host: &mut crate::RetainedHost,
        _: &crate::RetainedTick,
    ) -> Result<(), String> {
        if self.pending.replace(false) {
            let id = host
                .request_capture_recipe(host.ready_generation(), plain_recipe())
                .map_err(|error| error.to_string())?;
            self.requested.set(Some(id));
        }
        Ok(())
    }

    fn event(
        &mut self,
        host: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        self.events.borrow_mut().push(event.clone());
        if matches!(
            event,
            RetainedEvent::Presented { .. } | RetainedEvent::RenderedOffscreen { .. }
        ) {
            self.draws.set(self.draws.get() + 1);
            if self.prior_arrivals.get().is_none() {
                self.prior_arrivals
                    .set(self.gate.as_ref().map(Gate::arrivals));
            }
            if self.exit_on_draw {
                host.request_exit();
            }
        }
        Ok(())
    }
}

#[test]
fn prior_draw_exit_prevents_update_requested_capture_from_being_sent() {
    let (gpu, _device, _authority) = shared();
    let gate = Gate::closed();
    let mut driver = OrderedCaptureDriver {
        exit_on_draw: true,
        gate: Some(gate.clone()),
        ..OrderedCaptureDriver::default()
    };
    let pending = driver.pending.clone();
    let requested = driver.requested.clone();
    let prior_arrivals = driver.prior_arrivals.clone();
    let mut run = host(scene()).windowless(&mut driver, Some(gpu)).unwrap();
    run.hold_render_work(gate.clone());
    assert!(!run.frame().unwrap(), "earlier frame is held");
    gate.wait_for_arrivals(1);
    pending.set(true);
    gate.open_after(HELD);
    let deadline = Instant::now() + DEADLINE;
    while !run.is_closed() {
        let _ = run.frame().unwrap();
        assert!(Instant::now() < deadline, "prior event not delivered");
        std::thread::yield_now();
    }
    assert_eq!(gate.arrivals(), 1, "capture frame was never submitted");
    assert_eq!(
        prior_arrivals.get(),
        Some(1),
        "prior draw event was delivered"
    );
    assert!(run.is_closed(), "prior draw event closed the session");
    assert!(requested.get().is_some(), "capture was requested by update");
    run.shutdown().unwrap();
}
