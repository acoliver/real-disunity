//! Socket commands control when the retained driver advances. Window inputs and captures
//! stay on their game frames, including across held turns. Only the socket script replies.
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

pub(crate) struct SessionDriver {
    driver: PlayerRetainedDriver,
    session: SessionScript,
    awaiting_submission: bool,
}

impl SessionDriver {
    pub(crate) fn new(driver: PlayerRetainedDriver, session: SessionScript) -> Self {
        Self {
            driver,
            session,
            awaiting_submission: false,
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
        self.step(viewer, tick).map_err(|error| error.to_string())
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
            RetainedEvent::SettingsRefused { .. } => self.awaiting_submission = true,
            RetainedEvent::Presented { .. } | RetainedEvent::RenderedOffscreen { .. } => {
                self.awaiting_submission = false;
                self.on_presented().map_err(|error| error.to_string())?;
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
    let failed =
        |error: worldrunner_scene_viewer::ViewerError| PlayError::Invalid(error.to_string());
    let mut run = viewer
        .windowless(&mut session_driver, Some(shared))
        .map_err(|error| PlayError::Invalid(format!("the viewer cannot start: {error}")))?;
    let mut progress = std::time::Instant::now();
    while !run.is_closed() {
        if run.frame().map_err(failed)? {
            progress = std::time::Instant::now();
        } else if progress.elapsed() > Duration::from_mins(5) {
            return Err(PlayError::Invalid(
                "the session run submitted no frame in 300 s".into(),
            ));
        } else {
            std::thread::yield_now();
        }
        if !run.is_closed() {
            run.poll().map_err(failed)?;
        }
    }
    drop(run);
    socket.join();
    crate::retained_driver::finish(session_driver.driver, Ok(()))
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
}
