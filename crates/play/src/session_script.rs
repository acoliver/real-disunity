//! The session-driven counterpart of [`crate::window_script::WindowScript`]: turns come
//! from a [`crate::session_protocol::Session`] queue instead of a scheduled `PlayerWindow`.
//! `next` and `advance` mirror `WindowScript::next` and `WindowScript::advance`.
//!
//! A `step {ticks}` advances that many updates at the fixed step. A command waiting on a
//! capture holds the turn. `run_until` checks its condition after each presented update and
//! ends at its timeout with a named error. Results carry the update number and the host
//! clock (`DisunityHost::input_time`).
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::Duration;

use crate::session_protocol::{
    Condition, KeyAction, Session, SessionCommand, SessionResult, SessionTurn,
};
use worldrunner_disunity_runtime::{DisunityHost, HostError};
use worldrunner_scene_viewer::RetainedTick;
use worldrunner_world_simulation::{PointerButton, PointerEvent, TextInput};

use crate::{PlayError, keys::key_code, window_script::Turn};

pub(crate) struct SessionScript {
    session: Session,
    inbox: Receiver<SessionCommand>,
    replies: Sender<SessionResult>,
    fixed_dt: Duration,
    advanced: u64,
    pending_capture: Option<PathBuf>,
    capture_requested: bool,
    pending_pointer: VecDeque<PointerEvent>,
    pending_wait: Option<PendingWait>,
    pending_ui: Option<SessionCommand>,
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
            capture_requested: false,
            pending_pointer: VecDeque::new(),
            pending_wait: None,
            pending_ui: None,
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
        clicks: &[(u64, f64, f64)],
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

    pub(crate) fn quit(&self) -> bool {
        self.quit
    }

    pub(crate) fn pending_capture(&self) -> bool {
        self.pending_capture.is_some()
    }

    pub(crate) fn claim_capture_request(&mut self) -> Option<PathBuf> {
        if self.capture_requested {
            return None;
        }
        self.capture_requested = self.pending_capture.is_some();
        self.pending_capture.clone()
    }

    pub(crate) fn pending_wait(&self) -> Option<&PendingWait> {
        self.pending_wait.as_ref()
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
        if !self.pending_pointer.is_empty() {
            let frame = self.advanced;
            self.advanced += 1;
            return Turn::Advance {
                frame,
                keys: Vec::new(),
                pointer_events: Vec::new(),
                step: self.fixed_dt,
            };
        }
        match self.session.next_turn(false) {
            SessionTurn::Held => {
                if self.pending_step && self.session.is_idle() {
                    self.pending_step = false;
                    self.reply_ok_no_host(None);
                }
                Turn::Held
            }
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
        self.apply_pending(host)?;
        let nanos = u64::try_from(step.as_nanos())
            .map_err(|_| PlayError::Invalid("frame delta too long".into()))?;
        host.advance_with_render_span(nanos, 1_000_000_000, || {
            worldrunner_scene_viewer::cpu_profile::CpuProfile::span("managed_render")
        })?;
        Ok(())
    }

    pub(crate) fn apply_pending(&mut self, host: &mut DisunityHost) -> Result<(), PlayError> {
        for command in self.session.take_due() {
            self.apply_due(host, &command)?;
        }
        if let Some(event) = self.pending_pointer.pop_front() {
            push_pointer(host, event)?;
        }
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
                push_pointer(host, PointerEvent::Moved([*x, *y]))?;
            }
            SessionCommand::Click { x, y, button } => {
                let button = parse_button(button)?;
                self.pending_pointer
                    .push_back(PointerEvent::Moved([*x, *y]));
                self.pending_pointer.push_back(PointerEvent::Button {
                    button,
                    pressed: true,
                });
                self.pending_pointer.push_back(PointerEvent::Button {
                    button,
                    pressed: false,
                });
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
        self.capture_requested = false;
        self.reply_ok(host, None);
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

    pub(crate) fn handle_ui(
        &mut self,
        host: &mut DisunityHost,
        command: &SessionCommand,
        viewport: [u32; 2],
    ) -> Result<(), PlayError> {
        let labels = host.ui_labels(viewport).map_err(host_error)?;
        match command {
            SessionCommand::UiTree => {
                self.reply_labels(
                    host,
                    labels.into_iter().filter(|label| label.visible).collect(),
                );
            }
            SessionCommand::Find { label } | SessionCommand::ClickLabel { label, .. } => {
                if let SessionCommand::ClickLabel { nth, .. } = command {
                    match label_click(&labels, label, *nth) {
                        Ok((target, events)) => {
                            self.pending_pointer.extend(events);
                            self.reply_labels(host, vec![target]);
                        }
                        Err(error) => self.reply_error(error),
                    }
                } else {
                    let matches = find_labels(&labels, label);
                    if matches.is_empty() {
                        self.reply_error(format!("unknown label `{label}`"));
                        return Ok(());
                    }
                    self.reply_labels(host, matches);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn reply_labels(
        &self,
        host: &DisunityHost,
        labels: Vec<worldrunner_world_simulation::ui::UiLabel>,
    ) {
        let value = labels
            .into_iter()
            .map(|label| {
                serde_json::json!({
                    "object": format!("{:?}", label.object),
                    "text": label.text,
                    "screen_rect": label.screen_rect,
                    "visible": label.visible,
                })
            })
            .collect();
        self.reply_ok(host, Some(value));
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
                    if !self.quit {
                        self.quit = true;
                        self.reply_ok_no_host(None);
                    }
                }
                Ok(command @ SessionCommand::Step { .. }) => {
                    self.pending_step = true;
                    self.session.enqueue(command);
                }
                Ok(command) => self.session.enqueue(command),
                Err(TryRecvError::Disconnected) => {
                    // Sole-client disconnect: no sender remains, so no further
                    // command can arrive. Request exit at this turn without
                    // advancing or manufacturing a reply. Already-queued
                    // commands are abandoned with the disconnect.
                    self.quit = true;
                    return;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
    }
}

fn clocks(host: &DisunityHost) -> (f64, f64, f64) {
    let game = host.input_time().map_or(0.0, |d| d.as_secs_f64());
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

pub(crate) fn find_labels(
    labels: &[worldrunner_world_simulation::ui::UiLabel],
    query: &str,
) -> Vec<worldrunner_world_simulation::ui::UiLabel> {
    let visible = labels
        .iter()
        .filter(|label| label.visible)
        .collect::<Vec<_>>();
    let exact = visible
        .iter()
        .copied()
        .filter(|label| label.text == query)
        .collect::<Vec<_>>();
    let matches = if exact.is_empty() {
        visible
            .into_iter()
            .filter(|label| label.text.to_lowercase().contains(&query.to_lowercase()))
            .collect()
    } else {
        exact
    };
    matches.into_iter().cloned().collect()
}

pub(crate) fn label_click(
    labels: &[worldrunner_world_simulation::ui::UiLabel],
    query: &str,
    nth: Option<usize>,
) -> Result<(worldrunner_world_simulation::ui::UiLabel, Vec<PointerEvent>), String> {
    let matches = find_labels(labels, query);
    let target = match nth {
        Some(index) => matches.get(index),
        None => matches.first(),
    }
    .ok_or_else(|| format!("unknown label `{query}`"))?;
    let [x, y, width, height] = target.screen_rect;
    let centre = [f64::from(x + width / 2.0), f64::from(y + height / 2.0)];
    Ok((
        target.clone(),
        vec![
            PointerEvent::Moved(centre),
            PointerEvent::Button {
                button: PointerButton::Left,
                pressed: true,
            },
            PointerEvent::Button {
                button: PointerButton::Left,
                pressed: false,
            },
        ],
    ))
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
