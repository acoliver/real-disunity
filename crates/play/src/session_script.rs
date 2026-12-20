//! The session-driven counterpart of [`crate::window_script::WindowScript`]: turns come
//! from a [`worldrunner_session::Session`] queue instead of a scheduled `PlayerWindow`.
//! `next` and `advance` mirror `WindowScript::next` and `WindowScript::advance`.
//!
//! A `step {ticks}` advances that many updates at the fixed step. A command waiting on a
//! capture holds the turn. `run_until` checks its condition after each presented update and
//! ends at its timeout with a named error. Results carry the update number and the host
//! clock (`DisunityHost::input_time`).
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use worldrunner_disunity_runtime::{DisunityHost, HostError};
use worldrunner_scene_viewer::RetainedTick;
use worldrunner_session::{
    Condition, KeyAction, Session, SessionCommand, SessionResult, SessionTurn,
};
use worldrunner_world_simulation::{PointerButton, PointerEvent, TextInput};

use crate::{PlayError, keys::key_code, window_script::Turn};

pub(crate) struct SessionScript {
    session: Session,
    inbox: Receiver<SessionCommand>,
    replies: Sender<SessionResult>,
    fixed_dt: Duration,
    advanced: u64,
    pending_capture: Option<PathBuf>,
    pending_wait: Option<PendingWait>,
    pending_ui: Option<SessionCommand>,
    started: Option<Instant>,
    times: Vec<Duration>,
    pending_step: bool,
    quit: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct PendingWait {
    pub(crate) condition: Condition,
    pub(crate) timeout_ticks: u64,
    pub(crate) elapsed: u64,
}

impl SessionScript {
    pub(crate) fn new(
        inbox: Receiver<SessionCommand>,
        replies: Sender<SessionResult>,
        fixed_dt: Duration,
    ) -> Self {
        Self {
            session: Session::new(1),
            inbox,
            replies,
            fixed_dt,
            advanced: 0,
            pending_capture: None,
            pending_wait: None,
            pending_ui: None,
            started: None,
            times: Vec::new(),
            pending_step: false,
            quit: false,
        }
    }

    /// Seeds the queue with the existing `--key`, `--click` and `--capture` flags, turned
    /// into commands for the same queue as socket commands. Keys keep their codes; the
    /// caller maps a code back to a name before enqueueing, so the script only sees
    /// `SessionCommand`s.
    pub(crate) fn seed_window(
        &mut self,
        keys: &[(u64, u16, bool)],
        clicks: &[(u64, f32, f32)],
        captures: &[(u64, PathBuf)],
    ) {
        for (_, code, pressed) in keys {
            self.session.enqueue(SessionCommand::Key {
                name: format!("key{code}"),
                action: if *pressed {
                    KeyAction::Down
                } else {
                    KeyAction::Up
                },
            });
        }
        for (_, x, y) in clicks {
            self.session.enqueue(SessionCommand::Click {
                x: *x,
                y: *y,
                button: "left".into(),
            });
        }
        for (_, path) in captures {
            self.session
                .enqueue(SessionCommand::Capture { path: path.clone() });
        }
    }

    pub(crate) fn advanced(&self) -> u64 {
        self.advanced
    }

    pub(crate) fn times(&self) -> &[Duration] {
        &self.times
    }

    pub(crate) fn quit(&self) -> bool {
        self.quit
    }

    pub(crate) fn pending_capture(&self) -> bool {
        self.pending_capture.is_some()
    }

    pub(crate) fn pending_capture_path(&self) -> Option<PathBuf> {
        self.pending_capture.clone()
    }

    pub(crate) fn pending_wait(&self) -> Option<&PendingWait> {
        self.pending_wait.as_ref()
    }

    pub(crate) fn pending_ui(&self) -> Option<&SessionCommand> {
        self.pending_ui.as_ref()
    }

    pub(crate) fn take_pending_ui(&mut self) -> Option<SessionCommand> {
        self.pending_ui.take()
    }

    /// The next turn, mirroring `WindowScript::next`: hold while a capture is outstanding
    /// or the queue is empty, else advance one fixed step. A `run_until` wait advances one
    /// step per update until the caller completes or times out the wait.
    pub(crate) fn next(&mut self, _tick: &RetainedTick) -> Turn {
        self.poll_inbox();
        if self.pending_capture.is_some() || self.quit {
            return Turn::Held;
        }
        if self.pending_wait.is_some() {
            return self.advance_wait();
        }
        match self.session.next_turn(false) {
            SessionTurn::Held => Turn::Held,
            SessionTurn::Advance { .. } => {
                self.mirror_wait();
                let frame = self.advanced;
                self.advanced += 1;
                Turn::Advance {
                    frame,
                    keys: Vec::new(),
                    pointer_events: Vec::new(),
                    step: self.fixed_dt,
                }
            }
            SessionTurn::TimedOut { condition } => {
                self.pending_wait = None;
                self.reply_error(format!("condition timed out: {condition}"));
                Turn::Held
            }
        }
    }

    fn advance_wait(&mut self) -> Turn {
        let Some(wait) = &self.pending_wait else {
            return Turn::Held;
        };
        if wait.elapsed >= wait.timeout_ticks {
            let name = wait.condition.name();
            self.pending_wait = None;
            self.reply_error(format!("condition timed out: {name}"));
            return Turn::Held;
        }
        let frame = self.advanced;
        self.advanced += 1;
        if let Some(wait) = &mut self.pending_wait {
            wait.elapsed += 1;
        }
        Turn::Advance {
            frame,
            keys: Vec::new(),
            pointer_events: Vec::new(),
            step: self.fixed_dt,
        }
    }

    /// Mirrors the session's own `run_until` wait into `pending_wait`, so `next` advances
    /// one step per update and the caller can check the condition after each presentation.
    fn mirror_wait(&mut self) {
        if self.pending_wait.is_none()
            && let Some(wait) = self.session.active_wait().cloned()
        {
            self.pending_wait = Some(PendingWait {
                condition: wait.condition().clone(),
                timeout_ticks: wait.timeout_ticks(),
                elapsed: wait.elapsed(),
            });
        }
    }

    /// Delivers a turn to the host, mirroring `WindowScript::advance`: due commands that
    /// carry input are pushed before the step, then the host advances by the turn's step.
    pub(crate) fn advance(
        &mut self,
        host: &mut DisunityHost,
        turn: &Turn,
    ) -> Result<(), PlayError> {
        let Turn::Advance { step, .. } = turn else {
            return Ok(());
        };
        self.started = Some(Instant::now());
        for command in self.session.take_due() {
            self.apply_due(host, &command)?;
        }
        let nanos = u64::try_from(step.as_nanos())
            .map_err(|_| PlayError::Invalid("frame delta too long".into()))?;
        host.advance_with_render_span(nanos, 1_000_000_000, || {
            worldrunner_scene_viewer::cpu_profile::CpuProfile::span("managed_render")
        })?;
        Ok(())
    }

    fn apply_due(
        &mut self,
        host: &mut DisunityHost,
        command: &SessionCommand,
    ) -> Result<(), PlayError> {
        match command {
            SessionCommand::Key { name, action } => {
                let Some(code) = key_code(name) else {
                    return Err(PlayError::Invalid(format!("unknown key `{name}`")));
                };
                match action {
                    KeyAction::Down => push_key(host, code, true)?,
                    KeyAction::Up => push_key(host, code, false)?,
                    KeyAction::Tap => {
                        push_key(host, code, true)?;
                        push_key(host, code, false)?;
                    }
                }
            }
            SessionCommand::Text { text } => {
                push_text(host, &TextInput::Commit(text.clone()))?;
            }
            SessionCommand::Pointer { x, y } => {
                push_pointer(host, PointerEvent::Moved([f64::from(*x), f64::from(*y)]))?;
            }
            SessionCommand::Click { x, y, button } => {
                let button = parse_button(button)?;
                push_pointer(host, PointerEvent::Moved([f64::from(*x), f64::from(*y)]))?;
                push_pointer(
                    host,
                    PointerEvent::Button {
                        button,
                        pressed: true,
                    },
                )?;
                push_pointer(
                    host,
                    PointerEvent::Button {
                        button,
                        pressed: false,
                    },
                )?;
            }
            SessionCommand::Capture { path } => {
                self.pending_capture = Some(path.clone());
            }
            SessionCommand::Clock => self.reply_clock(host),
            SessionCommand::UiTree
            | SessionCommand::Find { .. }
            | SessionCommand::ClickLabel { .. } => {
                // Handled by the driver after the advance, which owns the UI tree.
                self.pending_ui = Some(command.clone());
            }
            SessionCommand::Step { .. }
            | SessionCommand::RunUntil { .. }
            | SessionCommand::Quit => {}
        }
        Ok(())
    }

    /// Records a delivered capture and replies with the frame and clock.
    pub(crate) fn capture_delivered(&mut self, host: &DisunityHost) {
        self.pending_capture = None;
        self.close_time();
        self.reply_ok(host, None);
    }

    pub(crate) fn close_time(&mut self) {
        if let Some(started) = self.started.take() {
            self.times.push(started.elapsed());
        }
    }

    /// Called after each presented update: completes a `run_until` wait whose condition
    /// the caller checked against the live UI tree, and reports the result.
    pub(crate) fn after_presented(&mut self, condition_met: bool) {
        if condition_met {
            self.pending_wait = None;
            self.session.complete_wait();
            self.reply_ok_no_host(None);
        } else if self.pending_step && self.session.is_idle() {
            self.pending_step = false;
            self.reply_ok_no_host(None);
        }
    }

    fn reply_ok(&self, host: &DisunityHost, value: Option<serde_json::Value>) {
        let clocks = clocks(host);
        let _ = self.replies.send(SessionResult::ok(
            self.advanced.saturating_sub(1),
            self.advanced,
            clocks.0,
            clocks.1,
            clocks.2,
            value,
        ));
    }

    fn reply_ok_no_host(&self, value: Option<serde_json::Value>) {
        let _ = self.replies.send(SessionResult::ok(
            self.advanced.saturating_sub(1),
            self.advanced,
            0.0,
            0.0,
            0.0,
            value,
        ));
    }

    fn reply_error(&self, message: String) {
        let _ = self.replies.send(SessionResult::error(
            self.advanced.saturating_sub(1),
            self.advanced,
            message,
        ));
    }

    fn reply_clock(&self, host: &DisunityHost) {
        let clocks = clocks(host);
        let _ = self.replies.send(SessionResult::ok(
            self.advanced.saturating_sub(1),
            self.advanced,
            clocks.0,
            clocks.1,
            clocks.2,
            Some(serde_json::json!({
                "game_time": clocks.0,
                "real_time": clocks.1,
                "unscaled_time": clocks.2,
            })),
        ));
    }

    /// Drains any command the socket thread has sent since the last update. The update
    /// loop never blocks on the socket: it takes what is already queued and moves on.
    pub(crate) fn poll_inbox(&mut self) {
        loop {
            match self.inbox.try_recv() {
                Ok(SessionCommand::Quit) => {
                    self.quit = true;
                    self.reply_ok_no_host(None);
                }
                Ok(command @ SessionCommand::Step { .. }) => {
                    self.pending_step = true;
                    self.session.enqueue(command);
                }
                Ok(command) => self.session.enqueue(command),
                Err(_) => break,
            }
        }
    }

    /// Blocks for the next command when the queue is idle, for a windowless run that
    /// would otherwise close. Returns `false` when the sender is gone.
    pub(crate) fn wait_for_command(&mut self, timeout: Duration) -> bool {
        match self.inbox.recv_timeout(timeout) {
            Ok(SessionCommand::Quit) => {
                self.quit = true;
                self.reply_ok_no_host(None);
                true
            }
            Ok(command) => {
                self.session.enqueue(command);
                true
            }
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => false,
        }
    }

    /// Whether the session still has work or a wait outstanding.
    pub(crate) fn has_work(&self) -> bool {
        !self.quit && (self.pending_wait.is_some() || self.pending_capture.is_some())
    }
}

fn clocks(host: &DisunityHost) -> (f64, f64, f64) {
    let game = host.input_time().map(|d| d.as_secs_f64()).unwrap_or(0.0);
    (game, game, game)
}

fn push_key(host: &mut DisunityHost, code: u16, pressed: bool) -> Result<(), PlayError> {
    let at = host.input_time().map_err(host_error)? + Duration::from_nanos(1);
    host.push_key(at, code, pressed).map_err(host_error)?;
    Ok(())
}

fn push_pointer(host: &mut DisunityHost, event: PointerEvent) -> Result<(), PlayError> {
    let at = host.input_time().map_err(host_error)? + Duration::from_nanos(1);
    host.push_pointer(at, event).map_err(host_error)?;
    Ok(())
}

fn push_text(host: &mut DisunityHost, text: &TextInput) -> Result<(), PlayError> {
    let at = host.input_time().map_err(host_error)? + Duration::from_nanos(1);
    host.push_text(at, text).map_err(host_error)?;
    Ok(())
}

fn host_error(error: HostError) -> PlayError {
    PlayError::Host(error)
}

fn parse_button(name: &str) -> Result<PointerButton, PlayError> {
    match name {
        "left" => Ok(PointerButton::Left),
        "right" => Ok(PointerButton::Right),
        "middle" => Ok(PointerButton::Middle),
        other => Err(PlayError::Invalid(format!(
            "unknown pointer button `{other}`"
        ))),
    }
}

#[cfg(test)]
#[path = "session_script_tests.rs"]
mod tests;
