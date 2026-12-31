//! Socket commands decide when to advance. The window script supplies scheduled inputs and
//! advances the host. Only socket commands own replies.
//!
//! A `step {ticks}` advances that many updates at the fixed step. A command waiting on a
//! capture holds the turn. `run_until` checks its condition after each presented update and
//! ends at its timeout with a named error. Results carry the update number and the host
//! clocks (`DisunityHost::game_time` and `DisunityHost::input_time`).
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::Duration;

use crate::session_protocol::{
    ButtonAction, Condition, KeyAction, Session, SessionCommand, SessionResult, SessionTurn,
    SessionWait,
};
use worldrunner_disunity_runtime::{DisunityHost, HostError};
use worldrunner_scene_viewer::RetainedTick;
use worldrunner_world_simulation::{PointerButton, PointerEvent, PointerWheel, TextInput};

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
    pending_ui: Option<SessionCommand>,
    pending_step: bool,
    outstanding: bool,
    quit: bool,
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
            pending_ui: None,
            pending_step: false,
            outstanding: false,
            quit: false,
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

    /// Gives back a claimed request the viewer could not take yet, so a later update claims it.
    pub(crate) fn release_capture_request(&mut self) {
        self.capture_requested = false;
    }

    pub(crate) fn pending_wait(&self) -> Option<&Condition> {
        self.session.active_wait().map(SessionWait::condition)
    }

    // The viewer can ask for another update before presenting the final allowed tick.
    // A zero-tick wait expires in next_turn without an update to present.
    fn final_wait(&self) -> Option<&Condition> {
        self.session
            .active_wait()
            .filter(|wait| wait.elapsed() > 0 && wait.elapsed() >= wait.timeout_ticks())
            .map(SessionWait::condition)
    }

    pub(crate) fn take_pending_ui(&mut self) -> Option<SessionCommand> {
        self.pending_ui.take()
    }

    /// The next turn, mirroring `WindowScript::next`: hold while a capture is outstanding
    /// or the queue is empty, else advance one fixed step. A `run_until` wait advances one
    /// step per update until the caller completes or times out the wait.
    pub(crate) fn next(&mut self, _tick: &RetainedTick) -> Turn {
        self.poll_inbox();
        if self.pending_capture() || self.quit || self.final_wait().is_some() {
            return Turn::Held;
        }
        if self.session.active_wait().is_none() && !self.pending_pointer.is_empty() {
            // A pointer turn belongs to no step or wait, so a refusal of this
            // update must not error one queued behind it.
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
                // A step finishes on the presentation of its final update, in
                // `after_presented`. Replying here would acknowledge a step
                // whose update may still be on the render thread.
                Turn::Held
            }
            SessionTurn::Advance { .. } => {
                self.outstanding = true;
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
                self.reply_error(format!("condition timed out: {condition}"));
                Turn::Held
            }
        }
    }

    pub(crate) fn apply_pending(&mut self, host: &mut DisunityHost) -> Result<(), PlayError> {
        // A newly accepted click starts on its next advancing turn. Popping its press
        // on the held command turn would give both edges the same host timestamp.
        if let Some(event) = self.pending_pointer.pop_front() {
            push_pointer(host, event)?;
        }
        for command in self.session.take_due() {
            self.apply_due(host, &command)?;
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
                    self.reply_error(format!("unknown key `{name}`"));
                    return Ok(());
                };
                match action {
                    KeyAction::Down => push_key(host, code, true)?,
                    KeyAction::Up => push_key(host, code, false)?,
                    KeyAction::Tap => {
                        push_key(host, code, true)?;
                        push_key(host, code, false)?;
                    }
                }
                self.reply_ok(host, None);
            }
            SessionCommand::Text { text } => {
                let pushed = push_text(host, &TextInput::Commit(text.clone()));
                self.reply_pushed(host, pushed)?;
            }
            SessionCommand::Pointer { x, y } => {
                push_pointer(host, PointerEvent::Moved([*x, *y]))?;
                self.reply_ok(host, None);
            }
            SessionCommand::Click { x, y, button } => {
                let Some(parsed) = parse_button(button) else {
                    self.reply_error(format!("unknown pointer button `{button}`"));
                    return Ok(());
                };
                push_pointer(host, PointerEvent::Moved([*x, *y]))?;
                self.pending_pointer.extend(button_edges(parsed));
                self.reply_ok(host, None);
            }
            SessionCommand::Button { button, action } => {
                let Some(parsed) = parse_button(button) else {
                    self.reply_error(format!("unknown pointer button `{button}`"));
                    return Ok(());
                };
                let event = PointerEvent::Button {
                    button: parsed,
                    pressed: *action == ButtonAction::Down,
                };
                let pushed = push_pointer(host, event);
                self.reply_pushed(host, pushed)?;
            }
            SessionCommand::Wheel { dx, dy } => {
                let event = PointerEvent::Wheel(PointerWheel::Lines([*dx, *dy]));
                let pushed = push_pointer(host, event);
                self.reply_pushed(host, pushed)?;
            }
            SessionCommand::Capture { .. } if self.advanced == 0 => {
                self.reply_error("capture requires a completed update".into());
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

    /// Clears the claimed capture and replies with its result exactly once.
    pub(crate) fn finish_capture(&mut self, host: &DisunityHost, result: Result<(), String>) {
        if !self.capture_requested {
            return;
        }
        self.pending_capture = None;
        self.capture_requested = false;
        match result {
            Ok(()) => self.reply_ok(host, None),
            Err(error) => self.reply_error(error),
        }
    }

    /// The viewer discarded the update in flight. If it belonged to a step or
    /// a wait, reply with the refusal once, discard the rest of that step or
    /// wait without replaying it, and keep the consumed tick. A refusal with
    /// no step or wait in flight (a held frame) replies nothing.
    pub(crate) fn refused_submission(&mut self) {
        if !self.outstanding {
            return;
        }
        self.outstanding = false;
        if self.session.active_wait().is_some() {
            self.session.complete_wait();
            self.reply_error("settings refused: update discarded before presentation".into());
            return;
        }
        if self.pending_step {
            self.pending_step = false;
            self.session.cancel_remaining();
            self.reply_error("settings refused: update discarded before presentation".into());
        }
    }

    /// Called after each presented update: completes a `run_until` wait whose condition
    /// the caller checked against the live UI tree, and reports the result.
    pub(crate) fn after_presented(&mut self, condition_met: bool) {
        self.outstanding = false;
        if condition_met && self.session.active_wait().is_some() {
            self.session.complete_wait();
            self.reply_ok_no_host(None);
        } else if let Some(condition) = self.final_wait().map(Condition::name) {
            self.session.complete_wait();
            self.reply_error(format!("condition timed out: {condition}"));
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

    /// Replies to an input command. Input the world refuses fails that command, not the session.
    fn reply_pushed(
        &self,
        host: &DisunityHost,
        pushed: Result<(), PlayError>,
    ) -> Result<(), PlayError> {
        match pushed {
            Ok(()) => self.reply_ok(host, None),
            Err(PlayError::Host(HostError::Native { message, .. })) => self.reply_error(message),
            Err(error) => return Err(error),
        }
        Ok(())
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
    let game = host.game_time().map_or(0.0, |time| time.as_secs_f64());
    let unscaled = host.input_time().map_or(0.0, |time| time.as_secs_f64());
    (game, unscaled, unscaled)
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
        std::iter::once(PointerEvent::Moved(centre))
            .chain(button_edges(PointerButton::Left))
            .collect(),
    ))
}

fn button_edges(button: PointerButton) -> [PointerEvent; 2] {
    [true, false].map(|pressed| PointerEvent::Button { button, pressed })
}

fn parse_button(name: &str) -> Option<PointerButton> {
    match name {
        "left" => Some(PointerButton::Left),
        "right" => Some(PointerButton::Right),
        "middle" => Some(PointerButton::Middle),
        _ => None,
    }
}

#[cfg(test)]
#[path = "session_script_tests.rs"]
mod tests;
