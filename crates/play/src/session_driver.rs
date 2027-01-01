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
    /// Whether the last submitted frame was held for a generation that has
    /// not been presented yet. `drive_session` cannot see the driver while
    /// the run borrows it, so the watchdog progress rule reads this flag
    /// instead of the driver's private state.
    progress_flag: PresentationFence,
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
            progress_flag: PresentationFence::default(),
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
            match self.driver.request_session_capture(viewer, frame, path) {
                Ok(true) => {}
                Ok(false) => self.session.release_capture_request(),
                Err(error) => {
                    self.session
                        .finish_capture(&self.driver.host, Err(error.to_string()));
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn step(&mut self, viewer: &mut RetainedHost, tick: &RetainedTick) -> Result<(), PlayError> {
        self.driver.retry_capture(viewer)?;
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
        if self.waiting_generation.is_some() {
            // The previous update accepted a generation whose presentation
            // has not arrived yet. Draw another frame, which retries
            // publication, without advancing the script: the step or wait
            // replies only on a presentation that includes the generation.
            // A refused preparation leaves `published` behind `accepted`
            // with nothing left to wait for, but it clears this flag.
            self.progress_flag.mark_submitted();
            self.fence.mark_submitted();
            return Ok(());
        }
        let before = viewer.accepted_generation();
        self.step(viewer, tick).map_err(|error| error.to_string())?;
        let after = viewer.accepted_generation();
        if after > before {
            self.waiting_generation = Some(after);
        }
        self.progress_flag.mark_presented();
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
                self.progress_flag.mark_presented();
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
                    self.progress_flag.mark_presented();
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
    let progress_flag = session_driver.progress_flag.clone();
    let mut run = viewer
        .windowless(&mut session_driver, Some(shared))
        .map_err(|error| PlayError::Invalid(format!("the viewer cannot start: {error}")))?;
    let result = drive_session(&mut run, &fence, &progress_flag, Duration::from_mins(5));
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
    progress_flag: &PresentationFence,
    limit: Duration,
) -> Result<(), PlayError> {
    let failed =
        |error: worldrunner_scene_viewer::ViewerError| PlayError::Invalid(error.to_string());
    let mut progress = std::time::Instant::now();
    while !run.is_closed() {
        if progress.elapsed() >= limit {
            return Err(PlayError::Invalid(format!(
                "the session run submitted no frame in {limit:?}"
            )));
        }
        // Collection alone keeps poll busy. Only the viewer's pending bit means
        // the same update needs another submission, without advancing the script.
        let submitted = match session_action(fence.is_outstanding(), run.needs_redraw()) {
            SessionAction::Update => {
                let submitted = run.frame().map_err(failed)?;
                if frame_is_progress(submitted, progress_flag.is_outstanding()) {
                    progress = std::time::Instant::now();
                }
                submitted
            }
            SessionAction::Retry => run.frame().map_err(failed)?,
            SessionAction::Poll => false,
        };
        if !submitted && !run.is_closed() {
            // With every frame slot taken, `frame` sends nothing, and a slot comes free only
            // when the device is polled.
            run.poll().map_err(failed)?;
            std::thread::yield_now();
        }
    }
    Ok(())
}

/// Whether a submitted frame counts as watchdog progress. Every submitted
/// frame counts, except frames drawn while the script is held for a
/// generation that has not been presented yet; those frames only retry
/// publication, and the watchdog must still expire if preparation stalls.
/// The progress flag is read after the frame because the update it runs
/// sets the flag for the held case.
fn frame_is_progress(submitted: bool, waiting_on_presentation: bool) -> bool {
    submitted && !waiting_on_presentation
}

#[cfg(test)]
#[path = "session_driver_tests.rs"]
mod tests;
