use super::refusal::{finish_preparation, hold, mesh_alpha_update};
use super::render_thread::DEADLINE;
use super::*;
use crate::{RetainedDriver, RetainedEventHost, RetainedTick};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};
use worldrunner_render_scene::compositor::{
    GamePasses, GameReturns, GameScene, GameSubmission, GameSubmissionKind,
};

#[derive(Debug, PartialEq)]
struct Facts(u64);
struct Record(u64);
#[derive(Default)]
struct Log {
    calls: Mutex<Vec<GameSubmission>>,
    marker: Mutex<u64>,
    with_facts: Mutex<bool>,
    omit_sample_record: Mutex<Option<u32>>,
    records_created: Mutex<Vec<u32>>,
}
struct Receiver(Arc<Log>);
impl GameScene for Receiver {
    type Edit = ();
    fn publish(&self, _: u64, (): ()) {}
    fn submitted(&self, submission: GameSubmission) -> GameReturns {
        self.0.calls.lock().unwrap().push(submission);
        let marker = *self.0.marker.lock().unwrap();
        let facts = *self.0.with_facts.lock().unwrap();
        let sample_ordinal = match submission.kind {
            GameSubmissionKind::Sample { ordinal, .. } => Some(ordinal),
            _ => None,
        };
        let sample_record = sample_ordinal.is_some_and(|ordinal| {
            if *self.0.omit_sample_record.lock().unwrap() == Some(ordinal) {
                false
            } else {
                self.0.records_created.lock().unwrap().push(ordinal);
                true
            }
        });
        let record_marker = sample_ordinal.map_or(marker, |ordinal| marker + u64::from(ordinal));
        GameReturns {
            facts: facts.then(|| Box::new(Facts(marker)) as Box<dyn std::any::Any + Send>),
            record: (matches!(
                submission.kind,
                GameSubmissionKind::Ordinary { capture: Some(_) }
            ) || sample_record)
                .then(|| Box::new(Record(record_marker)) as Box<dyn std::any::Any + Send>),
        }
    }
}

#[derive(Default)]
struct Taken {
    values: Vec<Option<u64>>,
    wrong_id_was_empty: Vec<bool>,
    second_take_was_empty: Vec<bool>,
}
struct TakingDriver(Rc<RefCell<Taken>>);
impl RetainedDriver for TakingDriver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        Ok(())
    }
    fn event(
        &mut self,
        host: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if let RetainedEvent::Capture { id, .. } = event {
            let wrong = host.take_capture_record(id.wrapping_add(100));
            let record = host.take_capture_record(*id);
            let value = record
                .and_then(|record| record.downcast::<Record>().ok())
                .map(|record| record.0);
            let second = host.take_capture_record(*id);
            let mut taken = self.0.borrow_mut();
            taken.wrong_id_was_empty.push(wrong.is_none());
            taken.values.push(value);
            taken.second_take_was_empty.push(second.is_none());
        }
        Ok(())
    }
}

fn host_with_receiver(log: Arc<Log>) -> RetainedHost {
    let mut host = host(crate::renderer::retained_tests::source());
    host.options.game.passes = GamePasses::new().with_scene(move || Receiver(log.clone()));
    host
}

/// Polls until `done`, and fails with `awaited` when it takes too long.
fn poll_until(run: &mut WindowlessRetained<'_>, awaited: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + DEADLINE;
    while !done() {
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "no {awaited}");
        std::thread::yield_now();
    }
}

fn pump_to_capture(run: &mut WindowlessRetained<'_>, taken: &Rc<RefCell<Taken>>) {
    let deadline = Instant::now() + DEADLINE;
    while taken.borrow().values.is_empty() {
        run.frame_settled().unwrap();
        run.poll().unwrap();
        assert!(Instant::now() < deadline, "no capture event");
        std::thread::yield_now();
    }
}

#[test]
fn capture_record_returns_with_its_capture_and_wrong_or_second_id_returns_nothing() {
    let log = Arc::new(Log::default());
    let taken = Rc::new(RefCell::new(Taken::default()));
    let mut driver = TakingDriver(taken.clone());
    let mut run = host_with_receiver(log.clone())
        .windowless(&mut driver, None)
        .unwrap();
    run.with_renderer(|renderer| renderer.hold_capture_readback(true));
    *log.marker.lock().unwrap() = 71;
    let first = run.host_mut().request_capture(0).unwrap();
    assert!(
        run.frame_settled().unwrap(),
        "first image is pending after its frame"
    );
    *log.marker.lock().unwrap() = 72;
    let second = run.host_mut().request_capture(0).unwrap();
    assert!(
        run.frame_settled().unwrap(),
        "second image is pending after its frame"
    );
    *log.marker.lock().unwrap() = 73;
    // Both flight slots stay taken until the GPU finishes the first two frames.
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    assert!(
        run.frame_settled().unwrap(),
        "later frame drew before readbacks were released"
    );
    assert!(
        taken.borrow().values.is_empty(),
        "held images have not reached the callbacks"
    );
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    run.with_renderer(|renderer| renderer.hold_capture_readback(false));
    poll_until(&mut run, "two delayed capture events", || {
        taken.borrow().values.len() == 2
    });
    let got = taken.borrow();
    assert_eq!(
        got.values,
        [Some(71), Some(72)],
        "capture records must follow their own delayed images"
    );
    assert_eq!(
        got.wrong_id_was_empty,
        [true, true],
        "wrong capture id must return no record for either capture"
    );
    assert_eq!(
        got.second_take_was_empty,
        [true, true],
        "each capture record must be consumed exactly once"
    );
    assert!(log.calls.lock().unwrap().iter().any(|call| call.kind
        == GameSubmissionKind::Ordinary {
            capture: Some(first)
        }));
    assert!(log.calls.lock().unwrap().iter().any(|call| call.kind
        == GameSubmissionKind::Ordinary {
            capture: Some(second)
        }));
    drop(got);
    run.shutdown().unwrap();
}

/// Replaces the scene with one whose receiver writes to `log`, and draws until it is installed.
fn install_replacement(run: &mut WindowlessRetained<'_>, log: Arc<Log>) {
    let content = crate::SceneContent {
        scene: crate::renderer::retained_tests::source(),
        camera: crate::tests::START_CAMERA,
        game: crate::GameRendering {
            passes: GamePasses::new().with_scene(move || Receiver(log.clone())),
            declared: None,
        },
        settings: None,
    };
    run.host_mut()
        .apply(RetainedUpdate::ReplaceScene(Box::new(content)))
        .unwrap();
    finish_preparation(run.host_mut());
    let generation = run.host().accepted_generation();
    let deadline = Instant::now() + DEADLINE;
    while run.host().ready_generation() < generation {
        run.frame_settled().unwrap();
        assert!(Instant::now() < deadline, "replacement was not installed");
        std::thread::yield_now();
    }
}

fn log_with_facts(marker: u64) -> Arc<Log> {
    let log = Arc::new(Log::default());
    *log.marker.lock().unwrap() = marker;
    *log.with_facts.lock().unwrap() = true;
    log
}

#[test]
fn facts_returned_with_the_installing_frame_replace_the_old_scene_facts() {
    let mut driver = TakingDriver(Rc::default());
    let mut run = host_with_receiver(log_with_facts(101))
        .windowless(&mut driver, None)
        .unwrap();
    assert!(run.frame_settled().unwrap(), "old scene frame was drawn");
    assert_eq!(
        run.host().game_facts::<Facts>(),
        Some(&Facts(101)),
        "old scene facts missing"
    );
    let new_log = log_with_facts(202);
    install_replacement(&mut run, new_log.clone());
    assert_eq!(
        run.host().game_facts::<Facts>(),
        Some(&Facts(202)),
        "facts of the new scene did not survive its installation"
    );
    *new_log.with_facts.lock().unwrap() = false;
    // The frames drawn while installing may still hold both flight slots.
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    assert!(run.frame_settled().unwrap(), "later frame was drawn");
    assert_eq!(
        run.host().game_facts::<Facts>(),
        Some(&Facts(202)),
        "a return without facts must keep the latest facts"
    );
    run.shutdown().unwrap();
}

#[test]
fn installing_a_scene_without_facts_clears_the_old_scene_facts() {
    let mut driver = TakingDriver(Rc::default());
    let mut run = host_with_receiver(log_with_facts(101))
        .windowless(&mut driver, None)
        .unwrap();
    assert!(run.frame_settled().unwrap(), "old scene frame was drawn");
    assert_eq!(
        run.host().game_facts::<Facts>(),
        Some(&Facts(101)),
        "old scene facts missing"
    );
    install_replacement(&mut run, Arc::new(Log::default()));
    assert_eq!(
        run.host().game_facts::<Facts>(),
        None,
        "old scene facts outlived their scene"
    );
    run.shutdown().unwrap();
}

/// The marker of an unsettled frame; every other marker counts as settled.
const UNSETTLED: u64 = 20;

fn settled(facts: Option<&Facts>) -> bool {
    facts.is_some_and(|facts| facts.0 != UNSETTLED)
}

#[test]
fn checked_admission_sees_a_newer_unsettled_frame_and_reserves_nothing() {
    let log = log_with_facts(10);
    let mut driver = TakingDriver(Rc::default());
    let mut run = host_with_receiver(log.clone())
        .windowless(&mut driver, None)
        .unwrap();
    assert!(run.frame_settled().unwrap(), "settled frame was drawn");
    assert_eq!(
        run.host().game_facts::<Facts>(),
        Some(&Facts(10)),
        "settled facts missing"
    );
    run.with_renderer(|renderer| renderer.drain()).unwrap();

    let held = hold(&mut run);
    *log.marker.lock().unwrap() = UNSETTLED;
    run.session.redraw_remote().unwrap();
    held.0.wait_for_arrivals(1);
    assert!(
        settled(run.host().game_facts::<Facts>()),
        "main still holds the settled facts while the newer frame is held"
    );
    // The request waits for the held frame, so another thread has to release it.
    held.0.open_after(Duration::from_millis(200));
    let refused = run
        .host_mut()
        .request_capture_recipe_checked::<Facts>(0, super::frame_reports::plain_recipe(), settled)
        .unwrap();
    assert_eq!(refused, None, "the newer frame's facts must refuse");
    assert!(
        !run.host().capture_pending(),
        "a refused request must not reserve a capture"
    );

    *log.marker.lock().unwrap() = 30;
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    assert!(run.frame_settled().unwrap(), "next settled frame was drawn");
    let admitted = run
        .host_mut()
        .request_capture_recipe_checked::<Facts>(0, super::frame_reports::plain_recipe(), settled)
        .unwrap();
    assert_eq!(
        admitted,
        Some(0),
        "settled facts admit one capture, and the refused request used no id"
    );
    assert!(run.host().capture_pending(), "the admitted capture waits");
    run.shutdown().unwrap();
}

#[test]
fn a_later_return_without_facts_keeps_the_latest_scene_facts() {
    let log = Arc::new(Log::default());
    *log.marker.lock().unwrap() = 333;
    let mut driver = TakingDriver(Rc::new(RefCell::new(Taken::default())));
    let mut run = host_with_receiver(log.clone())
        .windowless(&mut driver, None)
        .unwrap();
    *log.with_facts.lock().unwrap() = true;
    assert!(
        run.frame_settled().unwrap(),
        "fact-producing frame submitted"
    );
    assert_eq!(
        run.host().game_facts::<Facts>(),
        Some(&Facts(333)),
        "missing initial facts"
    );
    *log.with_facts.lock().unwrap() = false;
    assert!(
        run.frame_settled().unwrap(),
        "frame without facts submitted"
    );
    assert_eq!(
        run.host().game_facts::<Facts>(),
        Some(&Facts(333)),
        "a return without facts must keep the latest value"
    );
    run.shutdown().unwrap();
}

fn two_sample_recipe() -> crate::RetainedCaptureRecipe {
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
fn the_final_recipe_sample_record_is_delivered() {
    let log = Arc::new(Log::default());
    *log.marker.lock().unwrap() = 500;
    let taken = Rc::new(RefCell::new(Taken::default()));
    let mut driver = TakingDriver(taken.clone());
    let mut run = host_with_receiver(log.clone())
        .windowless(&mut driver, None)
        .unwrap();
    run.host_mut()
        .request_capture_recipe(0, two_sample_recipe())
        .unwrap();
    pump_to_capture(&mut run, &taken);
    assert_eq!(
        *log.records_created.lock().unwrap(),
        [0, 1],
        "both sample records were created"
    );
    assert_eq!(
        taken.borrow().values,
        [Some(501)],
        "missing final sample record"
    );
    run.shutdown().unwrap();
}

#[test]
fn a_recordless_final_recipe_sample_does_not_reuse_an_earlier_sample_record() {
    let log = Arc::new(Log::default());
    *log.marker.lock().unwrap() = 600;
    *log.omit_sample_record.lock().unwrap() = Some(1);
    let taken = Rc::new(RefCell::new(Taken::default()));
    let mut driver = TakingDriver(taken.clone());
    let mut run = host_with_receiver(log.clone())
        .windowless(&mut driver, None)
        .unwrap();
    run.host_mut()
        .request_capture_recipe(0, two_sample_recipe())
        .unwrap();
    pump_to_capture(&mut run, &taken);
    assert_eq!(
        *log.records_created.lock().unwrap(),
        [0],
        "the earlier sample supplied the only record"
    );
    assert_eq!(
        taken.borrow().values,
        [None],
        "recordless final sample must not inherit an earlier record"
    );
    run.shutdown().unwrap();
}

struct DropRecord(Arc<AtomicUsize>);
impl Drop for DropRecord {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// Counts the records made, and the drops of the first capture's record and of any later one.
#[derive(Default, Clone)]
struct DropState {
    created: Arc<AtomicUsize>,
    first_dropped: Arc<AtomicUsize>,
    later_dropped: Arc<AtomicUsize>,
}
struct DropReceiver(DropState);
impl GameScene for DropReceiver {
    type Edit = ();
    fn publish(&self, _: u64, (): ()) {}
    fn submitted(&self, submission: GameSubmission) -> GameReturns {
        let GameSubmissionKind::Ordinary { capture: Some(id) } = submission.kind else {
            return GameReturns::empty();
        };
        self.0.created.fetch_add(1, Ordering::SeqCst);
        let dropped = if id == 0 {
            &self.0.first_dropped
        } else {
            &self.0.later_dropped
        };
        GameReturns {
            facts: None,
            record: Some(Box::new(DropRecord(dropped.clone()))),
        }
    }
}
fn host_with_drop_receiver(state: &DropState) -> RetainedHost {
    let state = state.clone();
    let mut host = host(crate::renderer::retained_tests::source());
    host.options.game.passes = GamePasses::new().with_scene(move || DropReceiver(state.clone()));
    host
}
fn count(counter: &AtomicUsize) -> usize {
    counter.load(Ordering::SeqCst)
}

/// One capture event as the driver saw it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Outcome {
    id: u64,
    completed: bool,
    record: bool,
}
type Outcomes = Rc<RefCell<Vec<Outcome>>>;
struct DropDriver {
    outcomes: Outcomes,
    fail_capture: bool,
    take_record: bool,
}
impl DropDriver {
    fn taking(outcomes: &Outcomes) -> Self {
        Self {
            outcomes: outcomes.clone(),
            fail_capture: false,
            take_record: true,
        }
    }
}
impl RetainedDriver for DropDriver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        Ok(())
    }
    fn event(
        &mut self,
        host: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if let RetainedEvent::Capture { id, outcome, .. } = event {
            let record = self.take_record && host.take_capture_record(*id).is_some();
            self.outcomes.borrow_mut().push(Outcome {
                id: *id,
                completed: matches!(outcome, RetainedCaptureOutcome::Completed { .. }),
                record,
            });
            if self.fail_capture {
                return Err("capture callback failed".into());
            }
        }
        Ok(())
    }
}

#[test]
fn cancelling_a_dispatched_capture_drops_its_record() {
    let state = DropState::default();
    let outcomes = Outcomes::default();
    let mut driver = DropDriver::taking(&outcomes);
    let mut run = host_with_drop_receiver(&state)
        .windowless(&mut driver, None)
        .unwrap();
    run.with_renderer(|renderer| renderer.hold_capture_readback(true));
    let id = run.host_mut().request_capture(0).unwrap();
    assert!(run.frame_settled().unwrap(), "capture frame was drawn");
    assert_eq!(count(&state.created), 1, "missing record of the capture");
    assert_eq!(count(&state.first_dropped), 0, "record dropped too early");
    run.host_mut().lent().captures.cancel();
    // The renderer keeps the image, and the record with it, until the readback has finished.
    run.with_renderer(|renderer| renderer.hold_capture_readback(false));
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    poll_until(&mut run, "drop of the cancelled capture's record", || {
        count(&state.first_dropped) == 1
    });
    poll_until(&mut run, "event of the cancelled capture", || {
        !outcomes.borrow().is_empty()
    });
    assert_eq!(
        *outcomes.borrow(),
        [Outcome {
            id,
            completed: false,
            record: false
        }],
        "a cancelled capture is reported once, without its record"
    );
    run.shutdown().unwrap();
}

#[test]
fn settings_refusal_cancels_waiting_requests_while_dispatched_record_arrives() {
    let state = DropState::default();
    let outcomes = Outcomes::default();
    let mut driver = DropDriver::taking(&outcomes);
    let mut run = host_with_drop_receiver(&state)
        .windowless(&mut driver, None)
        .unwrap();
    run.with_renderer(|renderer| renderer.hold_capture_readback(true));
    let dispatched = run.host_mut().request_capture(0).unwrap();
    assert!(run.frame_settled().unwrap(), "capture frame was drawn");
    assert_eq!(count(&state.created), 1, "missing record of the capture");
    let update = mesh_alpha_update(run.host());
    run.host_mut().apply(update).unwrap();
    let generation = run.host().accepted_generation();
    let waiting = run.host_mut().request_capture(generation).unwrap();
    let refusal = ViewerError::Configuration(
        worldrunner_render_gpu::configuration::ConfigurationError::Budget {
            required: 269_247_480,
            budget: 268_615_936,
        },
    );
    assert!(
        run.host_mut().reject_settings(&refusal),
        "settings refusal was not applied"
    );
    run.with_renderer(|renderer| renderer.hold_capture_readback(false));
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    poll_until(&mut run, "events of both captures", || {
        outcomes.borrow().len() == 2
    });
    let mut got = outcomes.borrow().clone();
    got.sort_by_key(|outcome| outcome.id);
    assert_eq!(
        got,
        [
            Outcome {
                id: dispatched,
                completed: true,
                record: true
            },
            Outcome {
                id: waiting,
                completed: false,
                record: false
            }
        ],
        "only the waiting request is cancelled; the dispatched one keeps its record"
    );
    run.shutdown().unwrap();
}

#[test]
fn shutdown_delivers_held_outcomes_and_drops_remaining_records() {
    let state = DropState::default();
    let outcomes = Outcomes::default();
    let mut driver = DropDriver::taking(&outcomes);
    let mut run = host_with_drop_receiver(&state)
        .windowless(&mut driver, None)
        .unwrap();
    let held = run.host_mut().request_capture(0).unwrap();
    assert!(run.frame_settled().unwrap(), "first capture was drawn");
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    // Collects on the render thread without telling the driver, so main holds the outcome.
    run.with_renderer_and_host(|renderer, host| {
        renderer
            .poll()
            .and_then(|()| renderer.collect_render_host(host))
    })
    .unwrap();
    assert_eq!(run.host().capture_events.len(), 1, "main holds one outcome");
    let remaining = run.host_mut().request_capture(0).unwrap();
    // `frame` would deliver the held outcome first, so the renderer draws directly.
    let drawn = run
        .with_renderer_and_host(|renderer, host| {
            renderer.hold_capture_readback(true);
            renderer.render_frame(host).map(|output| output.is_some())
        })
        .unwrap();
    assert!(drawn, "second capture was drawn");
    assert!(outcomes.borrow().is_empty(), "nothing was delivered yet");
    assert_eq!(count(&state.created), 2, "missing records of both captures");
    run.shutdown().unwrap();
    assert_eq!(
        *outcomes.borrow(),
        [
            Outcome {
                id: held,
                completed: true,
                record: true
            },
            Outcome {
                id: remaining,
                completed: false,
                record: false
            }
        ],
        "shutdown delivers the held outcome with its record and cancels the rest"
    );
    assert_eq!(count(&state.first_dropped), 1, "taken record not dropped");
    // The renderer, with what it still holds, lives until the run is dropped.
    drop(run);
    let deadline = Instant::now() + DEADLINE;
    while count(&state.later_dropped) != 1 {
        assert!(Instant::now() < deadline, "remaining record not dropped");
        std::thread::yield_now();
    }
}

fn assert_untaken_record_drops(fail_capture: bool) {
    let state = DropState::default();
    let outcomes = Outcomes::default();
    let mut driver = DropDriver {
        outcomes: outcomes.clone(),
        fail_capture,
        take_record: false,
    };
    let mut run = host_with_drop_receiver(&state)
        .windowless(&mut driver, None)
        .unwrap();
    let id = run.host_mut().request_capture(0).unwrap();
    assert!(run.frame_settled().unwrap(), "capture frame was drawn");
    assert_eq!(count(&state.created), 1, "missing record of the capture");
    let mut callback_error = None;
    let deadline = Instant::now() + DEADLINE;
    while outcomes.borrow().is_empty() {
        match run.poll() {
            Ok(_) => {}
            Err(ViewerError::Driver(message)) => callback_error = Some(message),
            Err(error) => panic!("poll failed: {error}"),
        }
        assert!(Instant::now() < deadline, "no capture event");
        std::thread::yield_now();
    }
    assert_eq!(
        *outcomes.borrow(),
        [Outcome {
            id,
            completed: true,
            record: false
        }]
    );
    assert_eq!(
        callback_error.as_deref(),
        fail_capture.then_some("capture callback failed"),
        "the callback's own result reaches the caller"
    );
    assert_eq!(
        count(&state.first_dropped),
        1,
        "untaken record outlived its callback"
    );
    run.shutdown().unwrap();
}
#[test]
fn an_untaken_record_drops_after_a_successful_capture_callback() {
    assert_untaken_record_drops(false);
}
#[test]
fn an_untaken_record_drops_after_a_failing_capture_callback() {
    assert_untaken_record_drops(true);
}
