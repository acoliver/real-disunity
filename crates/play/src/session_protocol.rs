//! The session protocol: the commands a client sends, the results it reads back, and the turn
//! model the session script plays them through. It names no game or engine type.

use std::collections::VecDeque;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum SessionCommand {
    Step {
        ticks: u64,
    },
    RunUntil {
        condition: Condition,
        timeout_ticks: u64,
    },
    Capture {
        path: PathBuf,
    },
    Key {
        name: String,
        action: KeyAction,
    },
    Text {
        text: String,
    },
    Pointer {
        x: f64,
        y: f64,
    },
    Click {
        x: f64,
        y: f64,
        button: String,
    },
    /// Presses or releases a pointer button where the pointer is, so a drag can span steps.
    Button {
        button: String,
        action: ButtonAction,
    },
    /// Scrolls by lines, right and up for positive values.
    Wheel {
        dx: f64,
        dy: f64,
    },
    UiTree,
    Find {
        label: String,
    },
    ClickLabel {
        label: String,
        nth: Option<usize>,
    },
    Clock,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Condition {
    LabelPresent { label: String },
    LabelAbsent { label: String },
    LabelTextMatches { label: String, text: String },
    TickReached { tick: u64 },
}

impl Condition {
    pub fn name(&self) -> String {
        match self {
            Self::LabelPresent { label } => format!("label_present:{label}"),
            Self::LabelAbsent { label } => format!("label_absent:{label}"),
            Self::LabelTextMatches { label, text } => format!("label_text_matches:{label}:{text}"),
            Self::TickReached { tick } => format!("tick_reached:{tick}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    Down,
    Up,
    Tap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonAction {
    Down,
    Up,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionResult {
    pub frame: u64,
    pub tick: u64,
    pub game_time: f64,
    pub real_time: f64,
    pub unscaled_time: f64,
    pub value: Option<serde_json::Value>,
    pub error: Option<String>,
}

impl SessionResult {
    pub fn timeout(tick: u64, condition: &str) -> Self {
        Self {
            frame: 0,
            tick,
            game_time: 0.0,
            real_time: 0.0,
            unscaled_time: 0.0,
            value: None,
            error: Some(format!("condition timed out: {condition}")),
        }
    }

    pub fn ok(
        frame: u64,
        tick: u64,
        game_time: f64,
        real_time: f64,
        unscaled_time: f64,
        value: Option<serde_json::Value>,
    ) -> Self {
        Self {
            frame,
            tick,
            game_time,
            real_time,
            unscaled_time,
            value,
            error: None,
        }
    }

    pub fn error(frame: u64, tick: u64, message: impl Into<String>) -> Self {
        Self {
            frame,
            tick,
            game_time: 0.0,
            real_time: 0.0,
            unscaled_time: 0.0,
            value: None,
            error: Some(message.into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionTurn {
    Held,
    Advance { ticks: u64 },
    TimedOut { condition: String },
}

/// The active `run_until` wait. The caller checks label conditions after each
/// presented update and calls [`Session::complete_wait`] when one holds.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionWait {
    condition: Condition,
    timeout_ticks: u64,
    elapsed: u64,
}

impl SessionWait {
    pub fn condition(&self) -> &Condition {
        &self.condition
    }

    pub fn timeout_ticks(&self) -> u64 {
        self.timeout_ticks
    }

    pub fn elapsed(&self) -> u64 {
        self.elapsed
    }
}

pub struct Session {
    ticks_per_second: u64,
    commands: VecDeque<SessionCommand>,
    remaining_ticks: u64,
    tick: u64,
    due: Vec<SessionCommand>,
    wait: Option<SessionWait>,
    quit: bool,
}

impl Session {
    pub fn new(ticks_per_second: u64) -> Self {
        assert!(ticks_per_second > 0, "tick rate must be positive");
        Self {
            ticks_per_second,
            commands: VecDeque::new(),
            remaining_ticks: 0,
            tick: 0,
            due: Vec::new(),
            wait: None,
            quit: false,
        }
    }

    pub fn enqueue(&mut self, command: SessionCommand) {
        self.commands.push_back(command);
    }

    /// Non-advancing commands popped while looking for work, for the caller to apply
    /// before the next advance. Drained once.
    pub fn take_due(&mut self) -> Vec<SessionCommand> {
        std::mem::take(&mut self.due)
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn is_idle(&self) -> bool {
        self.commands.is_empty()
            && self.due.is_empty()
            && self.remaining_ticks == 0
            && self.wait.is_none()
    }

    pub fn quit_requested(&self) -> bool {
        self.quit
    }

    pub fn ticks_per_second(&self) -> u64 {
        self.ticks_per_second
    }

    /// Whether the active `run_until` condition holds at `tick`. Label conditions are
    /// evaluated by the caller against the live UI tree; this reports only tick conditions.
    pub fn condition_met(&self, tick: u64) -> bool {
        matches!(
            &self.wait,
            Some(wait) if matches!(wait.condition, Condition::TickReached { tick: target } if tick >= target)
        )
    }

    /// The active wait, if any.
    pub fn active_wait(&self) -> Option<&SessionWait> {
        self.wait.as_ref()
    }

    pub fn complete_wait(&mut self) {
        self.wait = None;
    }

    /// Drops the remaining ticks of a step whose update was discarded, so the
    /// step does not resume on the next update. The consumed tick stays counted.
    pub fn cancel_remaining(&mut self) {
        self.remaining_ticks = 0;
    }

    pub fn next_turn(&mut self, capture_pending: bool) -> SessionTurn {
        if capture_pending {
            return SessionTurn::Held;
        }
        if let Some(wait) = &self.wait {
            if wait.elapsed >= wait.timeout_ticks {
                let name = wait.condition.name();
                self.wait = None;
                return SessionTurn::TimedOut { condition: name };
            }
            self.tick += 1;
            if let Some(wait) = &mut self.wait {
                wait.elapsed += 1;
            }
            return SessionTurn::Advance { ticks: 1 };
        }
        while self.remaining_ticks == 0 {
            match self.commands.pop_front() {
                Some(SessionCommand::Step { ticks }) => {
                    if ticks == 0 {
                        continue;
                    }
                    self.remaining_ticks = ticks;
                }
                Some(SessionCommand::RunUntil {
                    condition,
                    timeout_ticks,
                }) => {
                    self.wait = Some(SessionWait {
                        condition,
                        timeout_ticks,
                        elapsed: 0,
                    });
                    return self.next_turn(capture_pending);
                }
                Some(SessionCommand::Quit) => {
                    self.quit = true;
                    return SessionTurn::Held;
                }
                Some(command) => self.due.push(command),
                None => return SessionTurn::Held,
            }
        }
        self.tick += 1;
        self.remaining_ticks -= 1;
        SessionTurn::Advance { ticks: 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::{SessionCommand, SessionResult};

    #[test]
    fn commands_decode_as_tagged_json_lines() {
        let command: SessionCommand =
            serde_json::from_str(r#"{"command":"step","ticks":3}"#).unwrap();
        assert_eq!(command, SessionCommand::Step { ticks: 3 });

        let lines = [
            r#"{"command":"button","button":"left","action":"down"}"#,
            r#"{"command":"button","button":"left","action":"up"}"#,
            r#"{"command":"wheel","dx":1.5,"dy":-2.0}"#,
        ];
        let decoded = lines.map(serde_json::from_str::<SessionCommand>);
        assert!(decoded.iter().all(Result::is_ok), "{decoded:?}");
        for (line, command) in lines.into_iter().zip(decoded) {
            let expected: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(serde_json::to_value(command.unwrap()).unwrap(), expected);
        }
    }

    #[test]
    fn waiting_conditions_have_named_timeout_results() {
        let command: SessionCommand = serde_json::from_str(
            r#"{"command":"run_until","condition":{"kind":"tick_reached","tick":10},"timeout_ticks":4}"#,
        )
        .unwrap();
        assert_eq!(
            command,
            super::SessionCommand::RunUntil {
                condition: super::Condition::TickReached { tick: 10 },
                timeout_ticks: 4,
            }
        );
        let result = SessionResult::timeout(6, "tick_reached:10");
        assert_eq!(result.tick, 6);
        assert_eq!(
            result.error.as_deref(),
            Some("condition timed out: tick_reached:10")
        );
    }

    #[test]
    fn queue_holds_while_capture_is_pending_then_advances_requested_ticks() {
        let mut session = super::Session::new(60);
        session.enqueue(SessionCommand::Step { ticks: 2 });
        session.enqueue(SessionCommand::Capture {
            path: "frame.png".into(),
        });

        assert_eq!(
            session.next_turn(false),
            super::SessionTurn::Advance { ticks: 1 }
        );
        assert_eq!(session.next_turn(true), super::SessionTurn::Held);
        assert_eq!(
            session.next_turn(false),
            super::SessionTurn::Advance { ticks: 1 }
        );
    }

    #[test]
    fn non_advancing_commands_surface_as_due_before_the_next_advance() {
        let mut session = super::Session::new(60);
        session.enqueue(SessionCommand::Key {
            name: "w".into(),
            action: super::KeyAction::Down,
        });
        session.enqueue(SessionCommand::Step { ticks: 1 });

        assert_eq!(
            session.next_turn(false),
            super::SessionTurn::Advance { ticks: 1 }
        );
        assert_eq!(
            session.take_due(),
            vec![SessionCommand::Key {
                name: "w".into(),
                action: super::KeyAction::Down,
            }]
        );
        assert_eq!(session.tick(), 1);
        assert!(session.take_due().is_empty(), "due drains once");
    }

    #[test]
    fn run_until_advances_until_its_condition_is_met() {
        let mut session = super::Session::new(60);
        session.enqueue(SessionCommand::RunUntil {
            condition: super::Condition::TickReached { tick: 3 },
            timeout_ticks: 10,
        });

        assert_eq!(
            session.next_turn(false),
            super::SessionTurn::Advance { ticks: 1 }
        );
        assert!(!session.condition_met(1));
        assert_eq!(
            session.next_turn(false),
            super::SessionTurn::Advance { ticks: 1 }
        );
        assert!(!session.condition_met(2));
        assert_eq!(
            session.next_turn(false),
            super::SessionTurn::Advance { ticks: 1 }
        );
        assert!(session.condition_met(3));
        session.complete_wait();
        assert_eq!(session.next_turn(false), super::SessionTurn::Held);
    }

    #[test]
    fn run_until_reports_a_named_timeout_after_timeout_ticks_advances() {
        let mut session = super::Session::new(60);
        session.enqueue(SessionCommand::RunUntil {
            condition: super::Condition::TickReached { tick: 100 },
            timeout_ticks: 2,
        });

        assert_eq!(
            session.next_turn(false),
            super::SessionTurn::Advance { ticks: 1 }
        );
        assert_eq!(
            session.next_turn(false),
            super::SessionTurn::Advance { ticks: 1 }
        );
        assert_eq!(
            session.next_turn(false),
            super::SessionTurn::TimedOut {
                condition: "tick_reached:100".into()
            }
        );
        assert_eq!(session.next_turn(false), super::SessionTurn::Held);
    }

    #[test]
    fn a_zero_tick_step_is_a_no_op_and_quit_ends_the_session() {
        let mut session = super::Session::new(60);
        session.enqueue(SessionCommand::Step { ticks: 0 });
        session.enqueue(SessionCommand::Step { ticks: 1 });
        session.enqueue(SessionCommand::Quit);

        assert_eq!(
            session.next_turn(false),
            super::SessionTurn::Advance { ticks: 1 }
        );
        assert_eq!(session.next_turn(false), super::SessionTurn::Held);
        assert!(session.quit_requested());
    }

    #[test]
    fn results_carry_frame_tick_and_clocks() {
        let result = SessionResult::ok(4, 7, 0.5, 0.5, 0.5, None);
        assert_eq!((result.frame, result.tick), (4, 7));
        assert_eq!(result.game_time.to_bits(), 0.5_f64.to_bits());
        assert!(result.error.is_none());
        let failed = SessionResult::error(2, 3, "no such label");
        assert_eq!(failed.error.as_deref(), Some("no such label"));
    }
}
