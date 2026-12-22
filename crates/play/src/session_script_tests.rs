//! The session script without a host: a queued `step 3` then `capture` advances three
//! updates, then one capture at update 3, then holds until the next command.

use super::*;
use crate::session_protocol::{Condition, SessionCommand};
use std::sync::mpsc;
use std::time::Duration;
use worldrunner_scene_viewer::RetainedTick;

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

const REFUSED: &str = "settings refused: update discarded before presentation";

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
    assert!(replies.try_recv().is_err(), "timeout before presentation");
    script.after_presented(false);
    let result = replies.try_recv().unwrap();
    assert_eq!(
        result.error.as_deref(),
        Some("condition timed out: tick_reached:100")
    );
}

#[test]
fn one_tick_wait_checks_its_final_condition_after_the_advance() {
    let (mut script, inbox, replies) = script();
    inbox
        .send(SessionCommand::RunUntil {
            condition: Condition::TickReached { tick: 1 },
            timeout_ticks: 1,
        })
        .unwrap();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(replies.try_recv().is_err(), "presentation owns the result");

    script.after_presented(true);
    let result = replies.try_recv().unwrap();
    assert_eq!((result.frame, result.tick), (0, 1));
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(script.advanced(), 1, "checking the wait adds no turn");
}

#[test]
fn one_tick_wait_miss_times_out_after_presentation_and_resumes_commands() {
    let (mut script, inbox, replies) = script();
    inbox
        .send(SessionCommand::RunUntil {
            condition: Condition::TickReached { tick: 2 },
            timeout_ticks: 1,
        })
        .unwrap();
    inbox.send(SessionCommand::Step { ticks: 1 }).unwrap();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(replies.try_recv().is_err(), "presentation owns the timeout");

    script.after_presented(false);
    let timed_out = replies.try_recv().unwrap();
    assert_eq!((timed_out.frame, timed_out.tick), (0, 1));
    assert_eq!(
        timed_out.error.as_deref(),
        Some("condition timed out: tick_reached:2")
    );
    assert_eq!(frame_of(&script.next(&tick())), Some(1));
    assert_eq!(script.advanced(), 2, "the resumed step advances once");
}

#[test]
fn label_lookup_reports_no_match_for_an_unknown_name() {
    assert!(super::find_labels(&[], "missing").is_empty());
}

#[test]
fn quit_stops_the_session() {
    let (mut script, inbox, _replies) = script();
    inbox.send(SessionCommand::Quit).unwrap();
    script.poll_inbox();
    assert!(script.quit());
    assert_eq!(script.next(&tick()), Turn::Held);
}

#[test]
fn click_label_queues_move_press_and_release_at_the_label_centre() {
    use worldrunner_world_simulation::{
        ObjectDesc, PointerButton, PointerEvent, World, WorldSettings, ui::UiLabel,
    };

    let mut world = World::new(WorldSettings::default()).unwrap();
    let labels = [UiLabel {
        object: world.create_object(ObjectDesc::default()).unwrap(),
        text: "Continue".into(),
        screen_rect: [17.5, 23.0, 80.0, 20.0],
        visible: true,
    }];
    let (_, events) = super::label_click(&labels, "Continue", None).unwrap();

    assert_eq!(
        events,
        [
            PointerEvent::Moved([57.5, 33.0]),
            PointerEvent::Button {
                button: PointerButton::Left,
                pressed: true,
            },
            PointerEvent::Button {
                button: PointerButton::Left,
                pressed: false,
            },
        ]
    );
}

#[test]
fn click_label_unknown_name_returns_an_error_without_input_events() {
    let labels = [];
    let result = super::label_click(&labels, "missing", None);

    assert_eq!(result.unwrap_err(), "unknown label `missing`");
}

#[test]
fn dropped_command_sender_requests_exit_without_advancing_or_replying() {
    let (mut script, inbox, replies) = script();
    drop(inbox);

    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(script.quit());
    assert_eq!(script.advanced(), 0);
    assert!(
        replies.try_recv().is_err(),
        "disconnect must not manufacture a reply"
    );

    assert_eq!(script.next(&tick()), Turn::Held);
    assert_eq!(script.advanced(), 0);
    assert!(replies.try_recv().is_err());
}

#[test]
fn dropped_command_sender_does_not_advance_a_queued_step() {
    let (mut script, inbox, replies) = script();
    inbox.send(SessionCommand::Step { ticks: 1 }).unwrap();
    drop(inbox);

    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(script.quit());
    assert_eq!(script.advanced(), 0);
    assert!(replies.try_recv().is_err());
}

#[test]
fn connected_empty_inbox_holds_without_quitting() {
    let (mut script, _inbox, replies) = script();

    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(!script.quit());
    assert_eq!(script.advanced(), 0);
    assert!(replies.try_recv().is_err());
}

#[test]
fn quit_replies_exactly_once_across_repeated_turns() {
    let (mut script, inbox, replies) = script();
    inbox.send(SessionCommand::Quit).unwrap();

    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(script.quit());
    assert_eq!(script.advanced(), 0);
    let result = replies.try_recv().unwrap();
    assert!(result.error.is_none());

    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(replies.try_recv().is_err(), "Quit must reply exactly once");
}

#[test]
fn a_timed_out_wait_replies_once_and_holds_until_the_next_command() {
    for limit in [0, 1, 2] {
        let (mut script, inbox, replies) = script();
        inbox
            .send(SessionCommand::RunUntil {
                condition: Condition::LabelPresent {
                    label: "missing".into(),
                },
                timeout_ticks: limit,
            })
            .unwrap();
        for frame in 0..limit {
            assert_eq!(frame_of(&script.next(&tick())), Some(frame));
            assert!(replies.try_recv().is_err(), "timeout before presentation");
            script.after_presented(false);
            if frame + 1 < limit {
                assert!(replies.try_recv().is_err(), "timeout before the last tick");
            }
        }
        assert_eq!(script.next(&tick()), Turn::Held);
        let timeout = replies.try_recv().unwrap();
        assert_eq!(timeout.tick, limit);
        assert_eq!(
            timeout.error.as_deref(),
            Some("condition timed out: label_present:missing")
        );
        assert_eq!(script.next(&tick()), Turn::Held);
        assert!(
            replies.try_recv().is_err(),
            "a second timeout would consume the next command's reply"
        );
        inbox.send(SessionCommand::Step { ticks: 1 }).unwrap();
        assert_eq!(frame_of(&script.next(&tick())), Some(limit));
        script.after_presented(false);
        let result = replies.try_recv().unwrap();
        assert_eq!(result.tick, limit + 1);
        assert!(result.error.is_none(), "{result:?}");
        assert!(replies.try_recv().is_err());
    }
}

#[test]
fn step_does_not_reply_on_a_held_turn_before_its_final_update_presents() {
    let (mut script, inbox, replies) = script();
    inbox.send(SessionCommand::Step { ticks: 1 }).unwrap();
    script.poll_inbox();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    // A second update handed out before the first presents must not reply:
    // the reply belongs to the presentation of the final update.
    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(
        replies.try_recv().is_err(),
        "a held turn must not acknowledge a step whose final update is outstanding"
    );
    script.after_presented(false);
    let result = replies.try_recv().unwrap();
    assert_eq!(result.tick, 1);
    assert!(result.error.is_none(), "{result:?}");
    assert!(replies.try_recv().is_err(), "the step replies exactly once");
}

#[test]
fn refused_final_step_update_errors_once_instead_of_acknowledging() {
    let (mut script, inbox, replies) = script();
    inbox.send(SessionCommand::Step { ticks: 2 }).unwrap();
    script.poll_inbox();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    script.after_presented(false);
    assert!(replies.try_recv().is_err());
    assert_eq!(frame_of(&script.next(&tick())), Some(1));
    script.refused_submission();

    let result = replies.try_recv().unwrap();
    assert_eq!(result.tick, 2);
    assert_eq!(result.error.as_deref(), Some(REFUSED));
    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(
        replies.try_recv().is_err(),
        "a refused step replies exactly once"
    );

    inbox.send(SessionCommand::Step { ticks: 1 }).unwrap();
    script.poll_inbox();
    assert_eq!(frame_of(&script.next(&tick())), Some(2));
    script.after_presented(false);
    let result = replies.try_recv().unwrap();
    assert_eq!(result.tick, 3);
    assert!(result.error.is_none(), "{result:?}");
}

#[test]
fn refused_nonfinal_step_update_errors_and_does_not_resume_the_step() {
    let (mut script, inbox, replies) = script();
    inbox.send(SessionCommand::Step { ticks: 3 }).unwrap();
    script.poll_inbox();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    script.refused_submission();

    let result = replies.try_recv().unwrap();
    assert_eq!(result.tick, 1);
    assert_eq!(result.error.as_deref(), Some(REFUSED));
    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(
        replies.try_recv().is_err(),
        "the discarded step must not resume or reply again"
    );

    inbox.send(SessionCommand::Step { ticks: 1 }).unwrap();
    script.poll_inbox();
    assert_eq!(frame_of(&script.next(&tick())), Some(1));
    script.after_presented(false);
    let result = replies.try_recv().unwrap();
    assert_eq!(result.tick, 2);
    assert!(result.error.is_none(), "{result:?}");
}

#[test]
fn refused_exact_deadline_wait_errors_instead_of_timing_out() {
    let (mut script, inbox, replies) = script();
    inbox
        .send(SessionCommand::RunUntil {
            condition: Condition::TickReached { tick: 1 },
            timeout_ticks: 1,
        })
        .unwrap();
    script.poll_inbox();

    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    script.refused_submission();

    let result = replies.try_recv().unwrap();
    assert_eq!(result.tick, 1);
    assert_eq!(result.error.as_deref(), Some(REFUSED));
    assert!(script.pending_wait().is_none());
    assert_eq!(script.next(&tick()), Turn::Held);
    assert!(
        replies.try_recv().is_err(),
        "the refused wait must not also report a timeout"
    );

    inbox.send(SessionCommand::Step { ticks: 1 }).unwrap();
    script.poll_inbox();
    assert_eq!(frame_of(&script.next(&tick())), Some(1));
    script.after_presented(false);
    let result = replies.try_recv().unwrap();
    assert_eq!(result.tick, 2);
    assert!(result.error.is_none(), "{result:?}");
}

#[test]
fn refused_held_frame_does_not_error_a_queued_step() {
    let (mut script, inbox, replies) = script();

    assert_eq!(script.next(&tick()), Turn::Held);
    inbox.send(SessionCommand::Step { ticks: 1 }).unwrap();
    script.poll_inbox();
    script.refused_submission();
    assert!(
        replies.try_recv().is_err(),
        "no update was in flight, so the refusal must not error the queued step"
    );
    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    script.after_presented(false);
    let result = replies.try_recv().unwrap();
    assert_eq!(result.tick, 1);
    assert!(result.error.is_none(), "{result:?}");
}

#[test]
fn refused_pointer_turn_does_not_error_a_step_that_has_not_started() {
    let (mut script, inbox, replies) = script();
    // A click is acknowledged at once and leaves its button edges pending.
    inbox
        .send(SessionCommand::Click {
            x: 10.0,
            y: 20.0,
            button: "left".into(),
        })
        .unwrap();
    script.poll_inbox();
    assert_eq!(script.next(&tick()), Turn::Held);
    // `apply_pending` drains the due click and queues its button edges on
    // the held turn.
    script.session.take_due();
    use worldrunner_world_simulation::PointerButton;
    script
        .pending_pointer
        .extend(super::button_edges(PointerButton::Left));
    // The pointer turn advances the game but takes no step or wait. Its
    // button edges are consumed by `apply_pending` on the advancing turn.
    assert_eq!(frame_of(&script.next(&tick())), Some(0));
    script.pending_pointer.clear();
    // A step queued while the pointer turn is in flight must not be charged
    // for a refusal of the pointer update.
    inbox.send(SessionCommand::Step { ticks: 3 }).unwrap();
    script.poll_inbox();
    script.refused_submission();
    assert!(
        replies.try_recv().is_err(),
        "a refused pointer turn must not error a step that has not started"
    );
    // The step now starts from its first tick; it must not wait for another
    // pointer turn first.
    for frame in 1..=3 {
        assert_eq!(frame_of(&script.next(&tick())), Some(frame));
        script.after_presented(false);
        if frame < 3 {
            assert!(replies.try_recv().is_err());
        }
    }
    let result = replies.try_recv().unwrap();
    // The refused pointer turn consumed one tick; the step adds three.
    assert_eq!(result.tick, 4);
    assert!(result.error.is_none(), "{result:?}");
}
