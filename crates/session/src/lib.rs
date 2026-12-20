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
