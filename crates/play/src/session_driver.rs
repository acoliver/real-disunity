//! The retained driver behind `play --session`. It plays a prepared player through the
//! same `PlayerRetainedDriver` machinery as the scheduled path, but decides each turn
//! from a [`crate::session_script::SessionScript`] instead of a scheduled
//! [`crate::window_script::WindowScript`].
//!
//! `next` asks the session script; `advance` delivers due input through the session
//! script; captures are requested from the window script exactly as in the scheduled
//! path, and a delivered capture completes the session script's pending capture.
//! `run_until` conditions are checked after each presented update. Tick conditions use
//! the session's own counter; label conditions are checked against the host's UI tree,
//! which part 3 wires up. Until then, a label wait runs to its timeout.
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use worldrunner_scene_viewer::{
    RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedTick,
};
use worldrunner_session::{SessionCommand, SessionResult};

use crate::retained_driver::PlayerRetainedDriver;
use crate::session_script::SessionScript;
use crate::session_socket::SessionSocket;
use crate::window_script::Turn;
use crate::{PlayError, PlayerWindow, PreparedPlayer};

pub(crate) struct SessionDriver {
    driver: PlayerRetainedDriver,
    session: SessionScript,
}

impl SessionDriver {
    pub(crate) fn new(driver: PlayerRetainedDriver, session: SessionScript) -> Self {
        Self { driver, session }
    }

    pub(crate) fn session(&mut self) -> &mut SessionScript {
        &mut self.session
    }

    pub(crate) fn finished(&self) -> bool {
        self.session.quit()
    }

    /// Requests exit from the viewer once the client quits, so the windowless
    /// loop closes. Called from `event` after the inner driver handles the event.
    fn maybe_exit(&self, viewer: &mut RetainedEventHost<'_>) {
        if self.session.quit() {
            viewer.request_exit();
        }
    }

    fn step(&mut self, viewer: &mut RetainedHost, tick: &RetainedTick) -> Result<(), PlayError> {
        let turn = self.session.next(tick);
        let Turn::Advance { frame, .. } = turn else {
            return Ok(());
        };
        self.driver
            .advance_session_frame(viewer, frame, &mut self.session)
    }

    fn on_presented(&mut self) {
        let Some(wait) = self.session.pending_wait().cloned() else {
            return;
        };
        let met = matches!(
            wait.condition,
            worldrunner_session::Condition::TickReached { tick } if self.session.advanced() >= tick
        );
        if met {
            self.session.after_presented(true);
        }
    }

    fn on_capture(&mut self, outcome: &worldrunner_scene_viewer::RetainedCaptureOutcome) {
        if self.session.pending_capture()
            && matches!(
                outcome,
                worldrunner_scene_viewer::RetainedCaptureOutcome::Completed { .. }
            )
        {
            self.session.capture_delivered(&self.driver.host);
        }
    }
}

impl RetainedDriver for SessionDriver {
    fn update(&mut self, viewer: &mut RetainedHost, tick: &RetainedTick) -> Result<(), String> {
        self.step(viewer, tick).map_err(|error| error.to_string())
    }

    fn event(
        &mut self,
        viewer: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        match event {
            RetainedEvent::Presented { .. } | RetainedEvent::RenderedOffscreen { .. } => {
                self.on_presented();
            }
            RetainedEvent::Capture { outcome, .. } => {
                self.on_capture(outcome);
            }
            _ => {}
        }
        let result = self.driver.event(viewer, event);
        self.maybe_exit(viewer);
        result
    }
}

/// Runs a prepared player windowless under a session socket at `path` until the
/// client quits. The socket thread reads JSON lines on its own thread and hands
/// commands to the update thread through a channel; the update loop never blocks
/// on the socket.
pub fn play_player_windowless_session(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    path: &std::path::Path,
    fixed_dt: Duration,
) -> Result<Vec<crate::driver::Capture>, PlayError> {
    let (commands, inbox) = std::sync::mpsc::channel();
    let (replies, results) = std::sync::mpsc::channel();
    let socket = SessionSocket::listen(path, commands, results)
        .map_err(|error| PlayError::Invalid(format!("session socket: {error}")))?;
    let mut session = SessionScript::new(inbox, replies, fixed_dt);
    let keys: Vec<(u64, u16, bool)> = window
        .keys
        .iter()
        .map(|key| (key.frame, key.code, key.pressed))
        .collect();
    let clicks: Vec<(u64, f32, f32)> = window
        .pointer_events
        .iter()
        .filter_map(|event| match event.event {
            worldrunner_world_simulation::PointerEvent::Moved([x, y]) => {
                Some((event.frame, x as f32, y as f32))
            }
            _ => None,
        })
        .collect();
    let captures: Vec<(u64, std::path::PathBuf)> = window.capture_files.clone();
    session.seed_window(&keys, &clicks, &captures);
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
            socket.join();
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
    socket.join();
    Ok(Vec::new())
}

/// Builds a session driver over a started window and returns the channels the socket
/// thread writes to. The caller owns the socket thread and joins it after the run.
pub(crate) fn start_session_driver(
    prepared: &PreparedPlayer,
    window: &PlayerWindow,
    fixed_dt: Duration,
) -> Result<
    (
        SessionDriver,
        Sender<SessionCommand>,
        Receiver<SessionResult>,
    ),
    PlayError,
> {
    let (commands, inbox) = std::sync::mpsc::channel();
    let (replies, results) = std::sync::mpsc::channel();
    let mut session = SessionScript::new(inbox, replies, fixed_dt);
    let keys: Vec<(u64, u16, bool)> = window
        .keys
        .iter()
        .map(|key| (key.frame, key.code, key.pressed))
        .collect();
    let clicks: Vec<(u64, f32, f32)> = window
        .pointer_events
        .iter()
        .filter_map(|event| match event.event {
            worldrunner_world_simulation::PointerEvent::Moved([x, y]) => {
                Some((event.frame, x as f32, y as f32))
            }
            _ => None,
        })
        .collect();
    let captures: Vec<(u64, std::path::PathBuf)> = window.capture_files.clone();
    session.seed_window(&keys, &clicks, &captures);
    let (_viewer, driver, _shared) =
        crate::retained_driver::start_driver_for_session(prepared, window)?;
    Ok((SessionDriver::new(driver, session), commands, results))
}
