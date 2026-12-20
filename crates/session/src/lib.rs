use std::collections::VecDeque;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum SessionCommand {
    Step { ticks: u64 },
    RunUntil { condition: Condition, timeout_ticks: u64 },
    Capture { path: PathBuf },
    Key { name: String, action: KeyAction },
    Text { text: String },
    Pointer { x: f32, y: f32 },
    Click { x: f32, y: f32, button: String },
    UiTree,
    Find { label: String },
    ClickLabel { label: String, nth: Option<usize> },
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    Down,
    Up,
    Tap,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionTurn {
    Held,
    Advance { ticks: u64 },
}

pub struct Session {
    ticks_per_second: u64,
    commands: VecDeque<SessionCommand>,
    remaining_ticks: u64,
}

impl Session {
    pub fn new(ticks_per_second: u64) -> Self {
        assert!(ticks_per_second > 0, "tick rate must be positive");
        Self {
            ticks_per_second,
            commands: VecDeque::new(),
            remaining_ticks: 0,
        }
    }

    pub fn enqueue(&mut self, command: SessionCommand) {
        self.commands.push_back(command);
    }

    pub fn next_turn(&mut self, capture_pending: bool) -> SessionTurn {
        if capture_pending {
            return SessionTurn::Held;
        }
        while self.remaining_ticks == 0 {
            match self.commands.pop_front() {
                Some(SessionCommand::Step { ticks }) => self.remaining_ticks = ticks,
                Some(SessionCommand::RunUntil { .. }) => return SessionTurn::Held,
                Some(SessionCommand::Capture { .. })
                | Some(SessionCommand::Key { .. })
                | Some(SessionCommand::Text { .. })
                | Some(SessionCommand::Pointer { .. })
                | Some(SessionCommand::Click { .. })
                | Some(SessionCommand::UiTree)
                | Some(SessionCommand::Find { .. })
                | Some(SessionCommand::ClickLabel { .. })
                | Some(SessionCommand::Clock)
                | Some(SessionCommand::Quit) => continue,
                None => return SessionTurn::Held,
            }
        }
        self.remaining_ticks -= 1;
        SessionTurn::Advance { ticks: 1 }
    }

    pub fn ticks_per_second(&self) -> u64 {
        self.ticks_per_second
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
    }

    #[test]
    fn waiting_conditions_have_named_timeout_results() {
        let command: SessionCommand = serde_json::from_str(
            r#"{"command":"run_until","condition":{"kind":"tick_reached","tick":10},"timeout_ticks":4}"#,
        )
        .unwrap();
        assert_eq!(
            command,
            SessionCommand::RunUntil {
                condition: super::Condition::TickReached { tick: 10 },
                timeout_ticks: 4,
            }
        );
        let result = SessionResult::timeout(6, "tick_reached:10");
        assert_eq!(result.tick, 6);
        assert_eq!(result.error.as_deref(), Some("condition timed out: tick_reached:10"));
    }

    #[test]
    fn queue_holds_while_capture_is_pending_then_advances_requested_ticks() {
        let mut session = super::Session::new(60);
        session.enqueue(SessionCommand::Step { ticks: 2 });
        session.enqueue(SessionCommand::Capture {
            path: "frame.png".into(),
        });

        assert_eq!(session.next_turn(false), super::SessionTurn::Advance { ticks: 1 });
        assert_eq!(session.next_turn(true), super::SessionTurn::Held);
        assert_eq!(session.next_turn(false), super::SessionTurn::Advance { ticks: 1 });
    }
}
