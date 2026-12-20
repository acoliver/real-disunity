//! The session script without a host: a queued `step 3` then `capture` advances three
//! updates, then one capture at update 3, then holds until the next command.

use super::*;
use std::sync::mpsc;
use std::time::Duration;
use worldrunner_scene_viewer::RetainedTick;
use worldrunner_session::{Condition, SessionCommand};

fn tick() -> RetainedTick {
    RetainedTick {
        frame: 0,
        elapsed: Duration::ZERO,
        dt: Duration::from_millis(10),
    }
}

fn script() -> (
    SessionScript,
    mpsc::Sender<SessionCommand>,
    mpsc::Receiver<SessionResult>,
) {
    let (inbox_tx, inbox_rx) = mpsc::channel();
    let (reply_tx, reply_rx) = mpsc::channel();
    (
        SessionScript::new(inbox_rx, reply_tx, Duration::from_millis(10)),
        inbox_tx,
        reply_rx,
    )
}

fn frame_of(turn: &Turn) -> Option<u64> {
    match turn {
        Turn::Advance { frame, .. } => Some(*frame),
        Turn::Held => None,
    }
}

#[test]
fn step_three_then_capture_advances_three_holds_then_captures_at_update_three() {
    let (mut script, inbox, _replies) = script();
    inbox.send(SessionCommand::Step { ticks: 3 }).unwrap();
    inbox
        .send(SessionCommand::Capture {
            path: "frame.png".into(),
        })
        .unwrap();
    script.poll_inbox();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    assert_eq!(frame_of(&script.next(&tick())), Some(1));
    assert_eq!(frame_of(&script.next(&tick())), Some(2));
    assert_eq!(script.advanced(), 3);
    // The capture is due after the third advance, so the next update holds.
    assert_eq!(script.next(&tick()), Turn::Held);
    assert_eq!(script.advanced(), 3, "a held update is not a game frame");
}

#[test]
fn step_replies_after_its_final_update_is_presented() {
    let (mut script, inbox, replies) = script();
    inbox.send(SessionCommand::Step { ticks: 2 }).unwrap();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    script.after_presented(false);
    assert!(replies.try_recv().is_err());
    assert_eq!(frame_of(&script.next(&tick())), Some(1));
    script.after_presented(false);
    let result = replies.try_recv().unwrap();
    assert_eq!((result.frame, result.tick), (1, 2));
    assert!(result.error.is_none());
}

#[test]
fn a_capture_waits_while_pending_and_then_a_step_advances_again() {
    let (mut script, inbox, _replies) = script();
    inbox.send(SessionCommand::Step { ticks: 1 }).unwrap();
    inbox
        .send(SessionCommand::Capture {
            path: "frame.png".into(),
        })
        .unwrap();
    script.poll_inbox();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    assert_eq!(script.next(&tick()), Turn::Held, "capture pending");
    // The script holds until the capture is delivered, then advances again.
    inbox.send(SessionCommand::Step { ticks: 1 }).unwrap();
    script.poll_inbox();
    assert_eq!(frame_of(&script.next(&tick())), Some(1));
}

#[test]
fn run_until_tick_reached_advances_until_the_tick_and_then_holds() {
    let (mut script, inbox, replies) = script();
    inbox
        .send(SessionCommand::RunUntil {
            condition: Condition::TickReached { tick: 2 },
            timeout_ticks: 10,
        })
        .unwrap();
    script.poll_inbox();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    assert!(script.pending_wait().is_some());
    assert_eq!(frame_of(&script.next(&tick())), Some(1));
    assert_eq!(script.advanced(), 2);
    script.after_presented(true);
    assert!(script.pending_wait().is_none());
    assert_eq!(script.next(&tick()), Turn::Held);
    let result = replies.try_recv().unwrap();
    assert_eq!(result.tick, 2);
    assert!(result.error.is_none());
}

#[test]
fn run_until_times_out_with_a_named_error() {
    let (mut script, inbox, replies) = script();
    inbox
        .send(SessionCommand::RunUntil {
            condition: Condition::TickReached { tick: 100 },
            timeout_ticks: 2,
        })
        .unwrap();
    script.poll_inbox();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    assert_eq!(frame_of(&script.next(&tick())), Some(1));
    assert_eq!(script.next(&tick()), Turn::Held);
    let result = replies.try_recv().unwrap();
    assert_eq!(
        result.error.as_deref(),
        Some("condition timed out: tick_reached:100")
    );
}

#[test]
fn ui_tree_error_names_the_missing_host_router() {
    let (script, _inbox, replies) = script();
    script.ui_unavailable(&SessionCommand::UiTree);
    let result = replies.try_recv().unwrap();
    assert_eq!(
        result.error.as_deref(),
        Some(
            "ui_tree unavailable: DisunityHost exposes rendered UI presentation only; the FFI session does not retain a UiRouter"
        )
    );
}

#[test]
fn quit_stops_the_session() {
    let (mut script, inbox, _replies) = script();
    inbox.send(SessionCommand::Quit).unwrap();
    script.poll_inbox();
    assert!(script.quit());
    assert_eq!(script.next(&tick()), Turn::Held);
}
