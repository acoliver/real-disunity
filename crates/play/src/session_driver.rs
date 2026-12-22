//! Socket commands control when the retained driver advances. Window inputs and captures
//! stay on their game frames, including across held turns. Only the socket script replies.
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use crate::retained_driver::PlayerRetainedDriver;
use crate::session_script::SessionScript;
use crate::session_socket::SessionSocket;
use crate::window_script::Turn;
use crate::{PlayError, PlayerWindow, PreparedPlayer};
use worldrunner_scene_viewer::{
    RetainedCaptureOutcome, RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost,
    RetainedTick,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SessionAction {
    Update,
    Poll,
    Retry,
}

fn session_action(outstanding: bool, needs_redraw: bool) -> SessionAction {
    match (outstanding, needs_redraw) {
        (true, true) => SessionAction::Retry,
        (true, false) => SessionAction::Poll,
        (false, _) => SessionAction::Update,
    }
}

fn session_timed_out(elapsed: Duration) -> bool {
    elapsed >= Duration::from_mins(5)
}

/// The windowless loop and its driver callbacks run on the same thread. Even a held
/// turn submits a frame, so finish it before reading the next socket command.
#[derive(Clone, Default)]
struct PresentationFence(Rc<Cell<bool>>);

impl PresentationFence {
    fn mark_submitted(&self) {
        self.0.set(true);
    }

    fn mark_presented(&self) {
        self.0.set(false);
    }

    fn is_outstanding(&self) -> bool {
        self.0.get()
    }
}

pub(crate) struct SessionDriver {
    driver: PlayerRetainedDriver,
    session: SessionScript,
    awaiting_submission: bool,
    fence: PresentationFence,
    /// The latest generation accepted by the update in flight, or `None`
    /// when no update has accepted one. A presentation drawn before that
    /// generation publishes still shows the previous scene, so the fence
    /// stays up until a presentation includes it or a refusal arrives.
    waiting_generation: Option<u64>,
}

impl SessionDriver {
    pub(crate) fn new(driver: PlayerRetainedDriver, session: SessionScript) -> Self {
        Self {
            driver,
            session,
            awaiting_submission: false,
            fence: PresentationFence::default(),
            waiting_generation: None,
        }
    }

    /// Requests exit from the viewer once the client quits, so the windowless
    /// loop closes. Called from `event` after the inner driver handles the event.
    fn maybe_exit(&self, viewer: &mut RetainedEventHost<'_>) {
        if self.session.quit() {
            viewer.request_exit();
        }
    }

    fn request_capture(&mut self, viewer: &mut RetainedHost) -> Result<(), PlayError> {
        // After a refusal the last frame statistics can still describe an older scene.
        if self.awaiting_submission {
            return Ok(());
        }
        if let Some(path) = self.session.claim_capture_request() {
            let frame = self.session.advanced().saturating_sub(1);
            if let Err(error) = self.driver.request_session_capture(viewer, frame, path) {
                self.session
                    .finish_capture(&self.driver.host, Err(error.to_string()));
                return Err(error);
            }
        }
        Ok(())
    }

    fn step(&mut self, viewer: &mut RetainedHost, tick: &RetainedTick) -> Result<(), PlayError> {
        // Do not consume a tick or a command while the window still needs its frame.
        if self.driver.holding_for_capture()? {
            return Ok(());
        }
        let turn = self.session.next(tick);
        self.session.apply_pending(&mut self.driver.host)?;
        if let Turn::Advance { step, .. } = turn {
            self.driver.step_session(viewer, step)?;
        } else if let Some(command) = self.session.take_pending_ui() {
            let size = self.driver.window_size();
            self.session
                .handle_ui(&mut self.driver.host, &command, size)?;
        }
        self.request_capture(viewer)
    }

    fn on_presented(&mut self) -> Result<(), PlayError> {
        if let Some(command) = self.session.take_pending_ui() {
            let size = self.driver.window_size();
            self.session
                .handle_ui(&mut self.driver.host, &command, size)?;
            return Ok(());
        }
        let Some(condition) = self.session.pending_wait() else {
            // A presentation still completes a finished step even when no
            // wait is active; skipping this would reply from the next `Held`
            // update instead of from this frame.
            self.session.after_presented(false);
            return Ok(());
        };
        let labels = self
            .driver
            .host
            .ui_labels(self.driver.window_size())
            .map_err(|error| PlayError::Invalid(error.to_string()))?;
        let met = match condition {
            crate::session_protocol::Condition::TickReached { tick } => {
                self.session.advanced() >= *tick
            }
            crate::session_protocol::Condition::LabelPresent { label } => {
                !super::session_script::find_labels(&labels, label).is_empty()
            }
            crate::session_protocol::Condition::LabelAbsent { label } => {
                super::session_script::find_labels(&labels, label).is_empty()
            }
            crate::session_protocol::Condition::LabelTextMatches { label, text } => {
                super::session_script::find_labels(&labels, label)
                    .iter()
                    .any(|found| found.text.contains(text))
            }
        };
        self.session.after_presented(met);
        Ok(())
    }

    fn on_capture(&mut self, outcome: &RetainedCaptureOutcome, written: &Result<(), String>) {
        let reply = match (written, outcome) {
            (Err(error), _) => Err(error.clone()),
            (Ok(()), RetainedCaptureOutcome::Cancelled) => Err("capture cancelled".into()),
            (Ok(()), RetainedCaptureOutcome::Completed { .. }) => Ok(()),
            (_, RetainedCaptureOutcome::RecipeCompleted { .. }) => return,
        };
        self.session.finish_capture(&self.driver.host, reply);
    }
}

impl RetainedDriver for SessionDriver {
    fn update(&mut self, viewer: &mut RetainedHost, tick: &RetainedTick) -> Result<(), String> {
        if let Some(generation) = self.waiting_generation
            && viewer.published_generation() < generation
        {
            // The previous update accepted a generation that has not published
            // yet. Draw another frame, which retries publication, without
            // advancing the script: the step or wait replies only on a
            // presentation that includes the generation.
            self.fence.mark_submitted();
            return Ok(());
        }
        let before = viewer.accepted_generation();
        self.step(viewer, tick).map_err(|error| error.to_string())?;
        let after = viewer.accepted_generation();
        if after > before {
            self.waiting_generation = Some(after);
        }
        // Held turns submit a frame too, so every successful update leaves a
        // submission outstanding until its presentation event clears the fence.
        self.fence.mark_submitted();
        Ok(())
    }

    fn render_thread_drain(&mut self, drain: worldrunner_scene_viewer::RenderDrain) {
        self.driver.render_thread_drain(drain);
    }

    fn event(
        &mut self,
        viewer: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        match event {
            RetainedEvent::SettingsRefused { .. } => {
                self.awaiting_submission = true;
                self.waiting_generation = None;
                self.fence.mark_presented();
                self.session.refused_submission();
            }
            RetainedEvent::Presented { .. } | RetainedEvent::RenderedOffscreen { .. } => {
                if let Some(generation) = self.waiting_generation
                    && generation > viewer.published_generation()
                {
                    // The frame still shows the previous scene; the update
                    // accepted this generation has not been published yet.
                    // The submission finished, so the fence drops and the
                    // loop draws again, but `update` holds the script until
                    // a presentation includes the generation.
                    self.awaiting_submission = false;
                    self.fence.mark_presented();
                } else {
                    self.waiting_generation = None;
                    self.awaiting_submission = false;
                    self.fence.mark_presented();
                    self.on_presented().map_err(|error| error.to_string())?;
                }
            }
            _ => {}
        }
        let result = self.driver.event(viewer, event);
        if let RetainedEvent::Capture { outcome, .. } = event {
            self.on_capture(outcome, &result);
        }
        self.maybe_exit(viewer);
        result
    }
}

/// Runs a prepared player windowless until its single client quits or disconnects.
/// The socket thread forwards commands through a channel so updates never wait
/// for input. It writes the Quit reply before closing the connection.
/// The client controls the session lifetime, regardless of `window.max_frames`.
/// Returns the captures and reports unwritten scheduled files after shutdown.
pub fn play_player_windowless_session(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    path: &std::path::Path,
    fixed_dt: Duration,
) -> Result<Vec<crate::driver::Capture>, PlayError> {
    if fixed_dt.is_zero() {
        return Err(PlayError::Invalid("session step must be positive".into()));
    }
    let (commands, inbox) = std::sync::mpsc::channel();
    let (replies, results) = std::sync::mpsc::channel();
    let socket = SessionSocket::listen(path, commands, results)
        .map_err(|error| PlayError::Invalid(format!("session socket: {error}")))?;
    let session = SessionScript::new(inbox, replies, fixed_dt);
    let (viewer, driver, shared) =
        crate::retained_driver::start_driver_for_session(prepared, window)?;
    let mut session_driver = SessionDriver::new(driver, session);
    let fence = session_driver.fence.clone();
    let mut run = viewer
        .windowless(&mut session_driver, Some(shared))
        .map_err(|error| PlayError::Invalid(format!("the viewer cannot start: {error}")))?;
    let result = drive_session(&mut run, &fence);
    drop(run);
    socket.join();
    match result {
        Ok(()) => crate::retained_driver::finish(session_driver.driver, Ok(())),
        Err(error) => Err(error),
    }
}

fn drive_session(
    run: &mut worldrunner_scene_viewer::WindowlessRetained<'_>,
    fence: &PresentationFence,
) -> Result<(), PlayError> {
    let failed =
        |error: worldrunner_scene_viewer::ViewerError| PlayError::Invalid(error.to_string());
    let mut progress = std::time::Instant::now();
    while !run.is_closed() {
        if session_timed_out(progress.elapsed()) {
            return Err(PlayError::Invalid(
                "the session run submitted no frame in 300 s".into(),
            ));
        }
        // Collection alone keeps poll busy. Only the viewer's pending bit means
        // the same update needs another submission, without advancing the script.
        // A held update that waits on an unpublished generation still submits
        // a frame each loop, so the watchdog resets only on a frame whose
        // publication advanced the published generation.
        let published_before = run.host().published_generation();
        match session_action(fence.is_outstanding(), run.needs_redraw()) {
            SessionAction::Update => {
                if run.frame().map_err(failed)?
                    && run.host().published_generation() > published_before
                {
                    progress = std::time::Instant::now();
                } else {
                    std::thread::yield_now();
                }
            }
            SessionAction::Poll => {
                run.poll().map_err(failed)?;
                std::thread::yield_now();
            }
            SessionAction::Retry => {
                run.frame().map_err(failed)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained_driver::ui_tests::fixture_turn;
    use crate::session_e2e_tests::{prepared, window};
    use crate::session_protocol::SessionCommand;
    use std::sync::mpsc;

    #[test]
    fn cancelling_a_claimed_capture_replies_once_and_releases_the_next_command() {
        let _turn = fixture_turn();
        let (prepared, _data) = prepared("session-ui.fixture");
        let (_viewer, driver, _gpu) =
            crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
        let (commands, inbox) = mpsc::channel();
        let (replies, results) = mpsc::channel();
        let dt = Duration::from_millis(16);
        let tick = RetainedTick {
            frame: 0,
            elapsed: Duration::ZERO,
            dt,
        };
        let mut driver = SessionDriver::new(driver, SessionScript::new(inbox, replies, dt));
        let cancelled = RetainedCaptureOutcome::Cancelled;
        driver.on_capture(&cancelled, &Ok(()));
        assert!(results.try_recv().is_err());
        commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
        assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
        driver.session.after_presented(false);
        assert!(results.try_recv().unwrap().error.is_none());
        commands
            .send(SessionCommand::Capture {
                path: "cancelled.png".into(),
            })
            .unwrap();
        assert_eq!(driver.session.next(&tick), Turn::Held);
        driver
            .session
            .apply_pending(&mut driver.driver.host)
            .unwrap();
        driver.on_capture(&cancelled, &Ok(()));
        assert!(
            results.try_recv().is_err(),
            "an unclaimed capture cannot reply"
        );
        assert!(driver.session.claim_capture_request().is_some());
        driver.on_capture(&cancelled, &Ok(()));
        let reply = results.try_recv().expect("cancelled capture never replied");
        assert_eq!((reply.frame, reply.tick), (0, 1));
        assert!(reply.error.unwrap().contains("cancelled"));
        assert!(!driver.session.pending_capture());
        driver.on_capture(&cancelled, &Ok(()));
        assert!(results.try_recv().is_err());
        commands.send(SessionCommand::Clock).unwrap();
        assert_eq!(driver.session.next(&tick), Turn::Held);
        driver
            .session
            .apply_pending(&mut driver.driver.host)
            .unwrap();
        let clock = results.try_recv().unwrap();
        assert_eq!((clock.frame, clock.tick), (0, 1));
        assert!(clock.error.is_none());
        assert!(clock.value.unwrap()["game_time"].is_number());
        assert!(results.try_recv().is_err());
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn pending_capture_stays_unclaimed_until_a_submission_after_refusal() {
        use worldrunner_render_plan::{SceneDirection, SceneSun};
        use worldrunner_scene_viewer::RetainedUpdate;

        let _turn = fixture_turn();
        let (prepared, _data) = prepared("session-ui.fixture");
        let (mut viewer, inner, _gpu) =
            crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
        let (commands, inbox) = mpsc::channel();
        let (replies, results) = mpsc::channel();
        let dt = Duration::from_millis(16);
        let tick = RetainedTick {
            frame: 0,
            elapsed: Duration::ZERO,
            dt,
        };
        let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
        commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
        assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
        driver.session.after_presented(false);
        assert!(results.try_recv().unwrap().error.is_none());
        let before = viewer.accepted_generation();
        let sun = SceneSun {
            direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
            irradiance_micro: 1_000_000,
        };
        let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
        viewer
            .apply(RetainedUpdate::Settings(Box::new(effects)))
            .unwrap();
        assert!(viewer.accepted_generation() > before);
        viewer.refuse_settings_for_test(&mut driver);
        assert!(viewer.statistics().is_none());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("held.png");
        commands
            .send(SessionCommand::Capture { path: path.clone() })
            .unwrap();
        for _ in 0..2 {
            driver
                .update(&mut viewer, &tick)
                .expect("capture must wait for a new submission");
            assert_eq!(driver.session.advanced(), 1);
            assert!(driver.session.pending_capture());
            assert!(!driver.driver.holding_for_capture().unwrap());
            assert!(results.try_recv().is_err());
            assert!(!path.exists());
        }
        assert_eq!(driver.session.claim_capture_request(), Some(path));
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn refused_step_update_errors_instead_of_acknowledging_on_next_tick() {
        use worldrunner_render_plan::{SceneDirection, SceneSun};
        use worldrunner_scene_viewer::RetainedUpdate;

        let _turn = fixture_turn();
        let (prepared, _data) = prepared("session-ui.fixture");
        let (mut viewer, inner, _gpu) =
            crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
        let (commands, inbox) = mpsc::channel();
        let (replies, results) = mpsc::channel();
        let dt = Duration::from_millis(16);
        let tick = RetainedTick {
            frame: 0,
            elapsed: Duration::ZERO,
            dt,
        };
        let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
        commands.send(SessionCommand::Step { ticks: 2 }).unwrap();
        assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
        driver.session.after_presented(false);
        assert!(results.try_recv().is_err());
        assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
        let sun = SceneSun {
            direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
            irradiance_micro: 1_000_000,
        };
        let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
        viewer
            .apply(RetainedUpdate::Settings(Box::new(effects)))
            .unwrap();
        viewer.refuse_settings_for_test(&mut driver);
        let reply = results
            .try_recv()
            .expect("refused final update must reply through the driver");
        assert_eq!(reply.tick, 2);
        assert_eq!(
            reply.error.as_deref(),
            Some("settings refused: update discarded before presentation")
        );
        assert_eq!(driver.session.next(&tick), Turn::Held);
        assert!(results.try_recv().is_err());
        commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
        assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
        driver.session.after_presented(false);
        let reply = results.try_recv().unwrap();
        assert_eq!(reply.tick, 3);
        assert!(reply.error.is_none(), "{reply:?}");
    }

    #[test]
    fn outstanding_frame_is_polled_until_viewer_requests_a_redraw() {
        assert_eq!(session_action(true, false), SessionAction::Poll);
        assert_eq!(session_action(true, true), SessionAction::Retry);
    }

    #[test]
    fn a_presented_submission_allows_a_new_update() {
        assert_eq!(session_action(false, true), SessionAction::Update);
        assert_eq!(session_action(false, false), SessionAction::Update);
        let fence = PresentationFence::default();
        fence.mark_submitted();
        assert_eq!(
            session_action(fence.is_outstanding(), false),
            SessionAction::Poll
        );
        fence.mark_presented();
        assert_eq!(
            session_action(fence.is_outstanding(), false),
            SessionAction::Update
        );
    }

    #[test]
    fn undrawn_retry_keeps_the_fence_until_a_delayed_presentation() {
        let fence = PresentationFence::default();
        fence.mark_submitted();
        assert_eq!(
            session_action(fence.is_outstanding(), true),
            SessionAction::Retry
        );
        assert!(fence.is_outstanding());
        assert_eq!(
            session_action(fence.is_outstanding(), false),
            SessionAction::Poll
        );
        fence.mark_presented();
        assert_eq!(
            session_action(fence.is_outstanding(), false),
            SessionAction::Update
        );
    }

    #[test]
    fn fence_clone_shares_the_outstanding_flag() {
        let fence = PresentationFence::default();
        let shared = fence.clone();
        fence.mark_submitted();
        assert!(shared.is_outstanding());
        shared.mark_presented();
        assert!(!fence.is_outstanding());
    }

    #[test]
    fn watchdog_expires_at_the_exact_limit() {
        assert!(!session_timed_out(Duration::from_secs(299)));
        assert!(session_timed_out(Duration::from_mins(5)));
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn stale_presentation_holds_the_step_until_the_generation_publishes() {
        use worldrunner_render_plan::{SceneDirection, SceneSun};
        use worldrunner_scene_viewer::RetainedUpdate;

        let _turn = fixture_turn();
        let (prepared, _data) = prepared("session-ui.fixture");
        let (mut viewer, inner, _gpu) =
            crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
        let (commands, inbox) = mpsc::channel();
        let (replies, results) = mpsc::channel();
        let dt = Duration::from_millis(16);
        let tick = RetainedTick {
            frame: 0,
            elapsed: Duration::ZERO,
            dt,
        };
        let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
        commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
        assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
        let sun = SceneSun {
            direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
            irradiance_micro: 1_000_000,
        };
        let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
        viewer
            .apply(RetainedUpdate::Settings(Box::new(effects)))
            .unwrap();
        let generation = viewer.accepted_generation();
        assert!(generation > viewer.published_generation());
        driver.waiting_generation = Some(generation);
        driver.fence.mark_submitted();
        let mut event_host = RetainedEventHost::new(&mut viewer);
        driver
            .event(
                &mut event_host,
                &RetainedEvent::Presented { frame: 0 },
            )
            .unwrap();
        // The stale presentation still shows the previous scene, so the
        // step must not reply, but the submission finished.
        assert!(!driver.fence.is_outstanding());
        assert!(results.try_recv().is_err());
        // The script must not advance while the generation is unpublished.
        let before = driver.session.advanced();
        driver.update(&mut viewer, &tick).unwrap();
        assert_eq!(driver.session.advanced(), before);
        assert!(results.try_recv().is_err());
        // Publish the generation, then a presentation completes the step.
        viewer.publish_next_edit_for_test();
        assert!(viewer.published_generation() >= generation);
        driver.waiting_generation = Some(generation);
        driver.fence.mark_submitted();
        let mut event_host = RetainedEventHost::new(&mut viewer);
        driver
            .event(
                &mut event_host,
                &RetainedEvent::Presented { frame: 1 },
            )
            .unwrap();
        assert!(!driver.fence.is_outstanding());
        let reply = results.try_recv().unwrap();
        assert_eq!(reply.tick, 1);
        assert!(reply.error.is_none(), "{reply:?}");
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn a_refusal_releases_the_waited_generation() {
        use worldrunner_render_plan::{SceneDirection, SceneSun};
        use worldrunner_scene_viewer::RetainedUpdate;

        let _turn = fixture_turn();
        let (prepared, _data) = prepared("session-ui.fixture");
        let (mut viewer, inner, _gpu) =
            crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
        let (commands, inbox) = mpsc::channel();
        let (replies, results) = mpsc::channel();
        let dt = Duration::from_millis(16);
        let tick = RetainedTick {
            frame: 0,
            elapsed: Duration::ZERO,
            dt,
        };
        let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
        commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
        assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
        let sun = SceneSun {
            direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
            irradiance_micro: 1_000_000,
        };
        let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
        viewer
            .apply(RetainedUpdate::Settings(Box::new(effects)))
            .unwrap();
        let generation = viewer.accepted_generation();
        assert!(generation > viewer.published_generation());
        driver.waiting_generation = Some(generation);
        driver.fence.mark_submitted();
        viewer.refuse_settings_for_test(&mut driver);
        assert_eq!(driver.waiting_generation, None);
        assert!(!driver.fence.is_outstanding());
        let reply = results.try_recv().unwrap();
        assert_eq!(reply.tick, 1);
        assert_eq!(
            reply.error.as_deref(),
            Some("settings refused: update discarded before presentation")
        );
        // A later step runs and replies normally.
        commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
        assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
        driver.session.after_presented(false);
        let reply = results.try_recv().unwrap();
        assert_eq!(reply.tick, 2);
        assert!(reply.error.is_none(), "{reply:?}");
    }

}
