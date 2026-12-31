//! What a script decides for each update of a window, without a game or a viewer: which updates
//! advance the game, which keys they deliver, how long a step they take, and when the run is
//! finished. A capture holds the game still until it arrives, so the frame it shows is the frame
//! it was asked for.

use super::*;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use worldrunner_render_scene::draw::SceneStatistics;
use worldrunner_render_scene::{Viewport, offscreen::RgbaImage};
use worldrunner_scene_viewer::{
    RetainedCaptureObservation, RetainedCaptureOutcome, TemporalHistoryReset,
};

const KEY: u16 = 119;

fn window(max_frames: u64, captures: &[u64], keys: &[ScheduledKey]) -> PlayerWindow {
    PlayerWindow {
        title: "script".into(),
        size: [8, 4],
        fixed_dt: Some(Duration::from_millis(10)),
        max_frames: Some(max_frames),
        capture_frames: captures.iter().copied().collect::<BTreeSet<_>>(),
        capture_files: Vec::new(),
        keys: keys.to_vec(),
        pointer_events: Vec::new(),
    }
}

/// The update numbered `frame` by the viewer, which took `dt` since the one before.
fn tick(frame: u64, dt_ms: u64) -> RetainedTick {
    RetainedTick {
        frame,
        elapsed: Duration::from_millis(dt_ms * frame),
        dt: Duration::from_millis(dt_ms),
    }
}

/// The game frame an update advanced to, or `None` for an update that held the game.
fn frame_of(turn: &Turn) -> Option<u64> {
    match turn {
        Turn::Advance { frame, .. } => Some(*frame),
        Turn::Held => None,
    }
}

#[test]
fn updates_after_a_capture_request_leave_the_game_alone_until_the_capture_arrives() {
    let mut script = WindowScript::new(&window(6, &[1], &[]));

    let first = [script.next(&tick(0, 10)), script.next(&tick(1, 10))];
    assert_eq!(first.each_ref().map(frame_of), [Some(0), Some(1)]);
    assert_eq!(script.due_capture(), Some(1));
    script.requested(7, 1);
    let held = [script.next(&tick(2, 10)), script.next(&tick(3, 10))];

    assert_eq!(held, [Turn::Held, Turn::Held]);
    assert_eq!(script.advanced(), 2, "the held updates are not game frames");
    script
        .delivered(7, &RetainedCaptureOutcome::Cancelled, 0)
        .unwrap();
    assert_eq!(frame_of(&script.next(&tick(4, 10))), Some(2));
}

#[test]
fn a_scheduled_key_arrives_at_its_game_frame_however_many_updates_were_held() {
    let key = ScheduledKey {
        frame: 2,
        code: KEY,
        pressed: true,
    };
    let mut script = WindowScript::new(&window(5, &[0], &[key]));

    assert_eq!(frame_of(&script.next(&tick(0, 10))), Some(0));
    script.requested(1, 0);
    for update in 1..=3 {
        assert_eq!(
            script.next(&tick(update, 10)),
            Turn::Held,
            "update {update}"
        );
    }
    script
        .delivered(1, &RetainedCaptureOutcome::Cancelled, 0)
        .unwrap();
    let second = script.next(&tick(4, 10));
    let third = script.next(&tick(5, 10));

    assert!(matches!(&second, Turn::Advance { frame: 1, keys, .. } if keys.is_empty()));
    assert_eq!(
        third,
        Turn::Advance {
            frame: 2,
            keys: vec![(KEY, true)],
            pointer_events: vec![],
            step: Duration::from_millis(10),
        }
    );
}

#[test]
fn a_settings_refusal_reports_only_the_discarded_capture_at_finish() {
    let mut script = WindowScript::new(&window(3, &[0, 1], &[]));
    script.next(&tick(0, 10));
    script.requested(1, 0);
    script.requested(2, 1);
    script.settings_refused(4);
    for (id, generation) in [(1, 3), (2, 5)] {
        script
            .delivered(id, &RetainedCaptureOutcome::Cancelled, generation)
            .unwrap();
    }
    assert_eq!(frame_of(&script.next(&tick(1, 10))), Some(1));
    let message = script.finish().unwrap_err().to_string();
    assert!(
        message.contains("frame 1") && message.contains("cancelled"),
        "{message}"
    );
    assert!(!message.contains("frame 0"), "{message}");
}

#[test]
fn the_run_is_finished_after_the_last_game_frame_once_every_capture_arrived() {
    let mut script = WindowScript::new(&window(2, &[1], &[]));
    assert!(!script.finished());
    script.next(&tick(0, 10));
    assert!(!script.finished(), "one of two frames");
    script.next(&tick(1, 10));
    script.requested(3, 1);
    assert!(
        !script.finished(),
        "the capture of the last frame has not arrived"
    );

    script
        .delivered(3, &RetainedCaptureOutcome::Cancelled, 0)
        .unwrap();

    assert!(script.finished());
    assert!(
        script.finish().unwrap().is_empty(),
        "a cancelled capture keeps nothing"
    );
}

#[test]
fn a_cancelled_capture_releases_the_hold_without_keeping_a_frame() {
    let mut script = WindowScript::new(&window(4, &[0], &[]));
    script.next(&tick(0, 10));
    script.requested(5, 0);
    assert_eq!(script.next(&tick(1, 10)), Turn::Held);

    script
        .delivered(5, &RetainedCaptureOutcome::Cancelled, 0)
        .unwrap();

    assert_eq!(frame_of(&script.next(&tick(2, 10))), Some(1));
    assert!(script.finish().unwrap().is_empty());

    let directory = tempfile::tempdir().unwrap();
    let cancelled_file = directory.path().join("cancelled.png");
    let completed_file = directory.path().join("completed.png");
    let open = window(4, &[], &[]);
    let mut script = WindowScript::new(&open);
    let mut viewer = RetainedHost::new(
        crate::scene_tables::SceneTables::initial_scene(None).unwrap(),
        crate::retained_driver::viewer_options(&open),
    )
    .unwrap();
    script.next(&tick(0, 10));
    script
        .request_session_capture(&mut viewer, 0, cancelled_file.clone())
        .unwrap();
    assert_eq!(script.next(&tick(1, 10)), Turn::Held);
    let cancelled_id = *script.pending.keys().next().unwrap();
    script
        .delivered(cancelled_id, &RetainedCaptureOutcome::Cancelled, 0)
        .unwrap();
    script
        .request_session_capture(&mut viewer, 0, completed_file.clone())
        .unwrap();
    let completed_id = *script.pending.keys().next().unwrap();
    assert_ne!(completed_id, cancelled_id);
    script.delivered(completed_id, &completed(), 0).unwrap();

    assert_eq!(frame_of(&script.next(&tick(1, 10))), Some(1));
    assert!(
        !cancelled_file.exists(),
        "a later request cannot write a cancelled file"
    );
    assert!(
        completed_file.exists(),
        "the completed request's file is written"
    );
    let kept = script.finish().unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].frame, 0);
}

#[test]
fn a_direct_capture_cannot_write_a_cancelled_scheduled_file() {
    let directory = tempfile::tempdir().unwrap();
    let scheduled = directory.path().join("refused.png");
    let direct = directory.path().join("direct.png");
    let mut open = window(3, &[0], &[]);
    open.capture_files = files(&[(0, &scheduled)]);
    let mut script = WindowScript::new(&open);
    let mut viewer = RetainedHost::new(
        crate::scene_tables::SceneTables::initial_scene(None).unwrap(),
        crate::retained_driver::viewer_options(&open),
    )
    .unwrap();
    assert_eq!(frame_of(&script.next(&tick(0, 10))), Some(0));
    script.request_capture(&mut viewer).unwrap();
    let scheduled_id = *script.pending.keys().next().unwrap();
    script.settings_refused(1);
    script
        .delivered(scheduled_id, &RetainedCaptureOutcome::Cancelled, 1)
        .unwrap();
    assert!(
        !scheduled.exists(),
        "a cancelled scheduled capture writes nothing"
    );
    assert!(script.cancelled.contains(&0));

    script
        .request_session_capture(&mut viewer, 0, direct.clone())
        .unwrap();
    let direct_id = *script.pending.keys().next().unwrap();
    assert_ne!(direct_id, scheduled_id);
    script.delivered(direct_id, &completed(), 0).unwrap();

    assert!(
        direct.exists(),
        "the direct capture from the restored frame is written"
    );
    assert!(
        !scheduled.exists(),
        "the cancelled scheduled capture must not be written by a later direct capture"
    );
    assert_eq!(script.captures.len(), 1);
    assert_eq!(script.captures[0].frame, 0);
    let error = script.finish().unwrap_err().to_string();
    assert!(
        error.contains("frame 0") && error.contains("refused.png"),
        "{error}"
    );
}

#[test]
fn a_frame_is_asked_for_once_however_often_it_is_asked_about() {
    let mut script = WindowScript::new(&window(3, &[0], &[]));
    script.next(&tick(0, 10));
    assert_eq!(script.due_capture(), Some(0));
    script.requested(2, 0);
    assert_eq!(script.due_capture(), None);
}

#[test]
fn without_a_fixed_step_the_first_game_frame_takes_none_and_later_ones_the_time_the_window_took() {
    let mut open = window(4, &[0], &[]);
    open.fixed_dt = None;
    let mut script = WindowScript::new(&open);

    let first = script.next(&tick(0, 16));
    script.requested(1, 0);
    assert_eq!(script.next(&tick(1, 17)), Turn::Held);
    script
        .delivered(1, &RetainedCaptureOutcome::Cancelled, 0)
        .unwrap();
    let second = script.next(&tick(2, 18));

    let step = |turn: &Turn| match turn {
        Turn::Advance { step, .. } => *step,
        Turn::Held => panic!("held"),
    };
    assert_eq!(step(&first), Duration::ZERO);
    assert_eq!(step(&second), Duration::from_millis(18));
}

#[test]
fn no_update_advances_the_game_past_the_last_frame_of_the_run() {
    let mut script = WindowScript::new(&window(2, &[], &[]));

    let turns: Vec<Turn> = (0..5)
        .map(|update| script.next(&tick(update, 10)))
        .collect();

    assert_eq!(
        turns.iter().map(frame_of).collect::<Vec<_>>(),
        [Some(0), Some(1), None, None, None]
    );
    assert_eq!(script.advanced(), 2);
}

#[test]
fn a_capture_that_has_not_arrived_in_the_limit_names_its_frame() {
    let mut script = WindowScript::new(&window(4, &[2], &[]));
    for update in 0..3 {
        script.next(&tick(update, 10));
    }
    assert_eq!(
        script.overdue(Duration::from_millis(1)),
        None,
        "none asked for yet"
    );
    script.requested(9, 2);
    assert_eq!(script.overdue(Duration::from_mins(5)), None, "not yet");

    std::thread::sleep(Duration::from_millis(3));

    assert_eq!(script.overdue(Duration::from_millis(1)), Some(2));
    script
        .delivered(9, &RetainedCaptureOutcome::Cancelled, 0)
        .unwrap();
    assert_eq!(script.overdue(Duration::from_millis(1)), None, "it arrived");
}

#[test]
fn direct_captures_reuse_the_last_submitted_generation_after_refusal() {
    let mut script = WindowScript::new(&window(1, &[], &[]));
    assert_eq!(script.direct_capture_generation(3, Some(1), 0), 3);
    script.settings_refused(2);
    assert_eq!(script.direct_capture_generation(3, Some(1), 0), 1);
    script.requested(7, 0);
    script.delivered(7, &completed(), 1).unwrap();
    assert_eq!(script.direct_capture_generation(3, Some(1), 0), 1);
}

#[test]
fn direct_captures_prefer_accepted_generations_when_work_is_queued_or_submitted() {
    let mut script = WindowScript::new(&window(1, &[], &[]));
    script.settings_refused(2);
    assert_eq!(script.direct_capture_generation(3, Some(1), 1), 3);
    assert_eq!(script.direct_capture_generation(4, Some(3), 0), 4);
    script.settings_refused(5);
    assert_eq!(script.direct_capture_generation(5, Some(4), 0), 4);
}

/// A delivered 2 by 1 capture: a red pixel and a blue one.
pub(super) fn completed() -> RetainedCaptureOutcome {
    RetainedCaptureOutcome::Completed {
        frame: 0,
        observation: Box::new(RetainedCaptureObservation {
            final_sample: worldrunner_scene_viewer::RetainedCaptureSample {
                frame: 0,
                ordinal: 0,
                renderer_generation: 0,
                scene_submission: 1,
                submission: 1,
            },
            generation: 0,
            scene: SceneStatistics::default(),
            temporal_history_reset: TemporalHistoryReset::default(),
            display_diagnostic: None,
        }),
        time: Duration::ZERO,
        image: RgbaImage {
            viewport: Viewport {
                width: 2,
                height: 1,
            },
            pixels: vec![255, 0, 0, 255, 0, 0, 255, 255],
        },
    }
}

fn files(frames: &[(u64, &Path)]) -> Vec<(u64, PathBuf)> {
    frames
        .iter()
        .map(|(frame, file)| (*frame, (*file).to_owned()))
        .collect()
}

#[test]
fn a_delivered_capture_is_in_every_file_asked_for_its_frame_while_the_run_goes_on() {
    let directory = tempfile::tempdir().unwrap();
    let (first, second, later) = (
        directory.path().join("a.png"),
        directory.path().join("b.png"),
        directory.path().join("c.png"),
    );
    let mut open = window(6, &[], &[]);
    open.capture_files = files(&[(1, &first), (1, &second), (4, &later)]);
    let mut script = WindowScript::new(&open);
    script.next(&tick(0, 10));
    script.next(&tick(1, 10));
    assert_eq!(script.due_capture(), Some(1));
    script.requested(3, 1);

    script.delivered(3, &completed(), 0).unwrap();

    assert!(!script.finished(), "frame 4 is still to come");
    assert!(first.exists() && second.exists(), "the delivered frame");
    assert!(!later.exists(), "a frame not reached has no file");
    let decoder = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(&first).unwrap(),
    ));
    let mut reader = decoder.read_info().unwrap();
    let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut rgb).unwrap();
    assert_eq!(
        rgb,
        [255, 0, 0, 0, 0, 255],
        "the capture's pixels, without alpha"
    );
}

#[test]
fn a_capture_write_failure_names_the_frame_and_failed_file() {
    let directory = tempfile::tempdir().unwrap();
    let written = directory.path().join("first.png");
    let failed = directory.path().join("missing").join("second.png");
    let mut open = window(2, &[], &[]);
    open.capture_files = files(&[(1, &written), (1, &failed)]);
    let mut script = WindowScript::new(&open);
    script.next(&tick(0, 10));
    script.next(&tick(1, 10));
    script.requested(3, 1);

    let error = script
        .delivered(3, &completed(), 0)
        .unwrap_err()
        .to_string();

    assert!(error.contains("frame 1"), "{error}");
    assert!(error.contains(&failed.display().to_string()), "{error}");
    assert!(written.is_file());
    assert!(!failed.exists());
}

#[test]
fn a_requested_file_whose_frame_never_arrived_fails_the_run_naming_it() {
    let directory = tempfile::tempdir().unwrap();
    let (written, missing) = (
        directory.path().join("a.png"),
        directory.path().join("b.png"),
    );
    let mut open = window(4, &[], &[]);
    open.capture_files = files(&[(0, &written), (3, &missing)]);
    let mut script = WindowScript::new(&open);
    script.next(&tick(0, 10));
    script.requested(1, 0);
    script.delivered(1, &completed(), 0).unwrap();

    let error = script.finish().unwrap_err().to_string();

    assert!(written.exists());
    assert!(
        error.contains("frame 3") && error.contains("b.png") && !error.contains("a.png"),
        "{error}"
    );
}

#[test]
fn a_frame_asked_for_only_by_file_is_captured_and_checked_against_the_run_length() {
    let mut open = window(4, &[], &[]);
    open.capture_files = files(&[(4, Path::new("late.png"))]);

    let error = open.validate().unwrap_err().to_string();

    assert!(
        error.contains("screen frame 4 is not among the 4 frames the run plays"),
        "{error}"
    );
    open.capture_files = files(&[(2, Path::new("ok.png"))]);
    let mut script = WindowScript::new(&open);
    script.next(&tick(0, 10));
    script.next(&tick(1, 10));
    script.next(&tick(2, 10));
    assert_eq!(script.due_capture(), Some(2));
}

fn failed_check(called: std::rc::Rc<std::cell::Cell<bool>>, reason: &'static str) -> CaptureCheck {
    CaptureCheck::new(move || {
        called.set(true);
        Err(PlayError::Invalid(reason.into()))
    })
}

#[test]
fn completed_png_is_not_written_when_a_request_local_check_fails() {
    for reason in ["pending", "replaced", "refused", "cancelled"] {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join(format!("{reason}.png"));
        let called = std::rc::Rc::new(std::cell::Cell::new(false));
        let mut open = window(1, &[], &[]);
        open.capture_files = files(&[(0, &original)]);
        let mut script = WindowScript::new(&open);
        script.next(&tick(0, 10));
        script.requested_with_check(
            1,
            0,
            None,
            Some(failed_check(called.clone(), reason)),
            #[cfg(feature = "test-support")]
            None,
        );

        let delivery = script.delivered(1, &completed(), 0);

        assert!(called.get(), "{reason} check must run at delivery");
        assert!(
            !original.exists(),
            "{reason} check cannot validate the original"
        );
        assert!(delivery.unwrap_err().to_string().contains(reason));
        assert!(script.captures.is_empty());
        assert_eq!(script.unwritten, files(&[(0, &original)]));
        assert!(script.take_terminal_captures().is_empty());
    }
}

#[test]
fn an_enqueued_request_does_not_validate_another_requests_png() {
    let directory = tempfile::tempdir().unwrap();
    let rejected = directory.path().join("rejected.png");
    let accepted = directory.path().join("accepted.png");
    let mut open = window(2, &[], &[]);
    open.capture_files = files(&[(0, &rejected), (1, &accepted)]);
    let mut script = WindowScript::new(&open);
    let calls = std::rc::Rc::new(std::cell::Cell::new(false));
    script.requested_with_check(
        1,
        0,
        None,
        Some(failed_check(calls.clone(), "pending")),
        #[cfg(feature = "test-support")]
        None,
    );
    script.requested_with_check(
        2,
        1,
        None,
        Some(CaptureCheck::new(|| Ok(None))),
        #[cfg(feature = "test-support")]
        None,
    );

    script.delivered(2, &completed(), 0).unwrap();
    assert!(accepted.exists());
    assert!(!calls.get());
    let failed = script.delivered(1, &completed(), 0);
    assert!(!rejected.exists());
    assert!(failed.is_err());
    assert_eq!(script.captures.len(), 1);
    assert_eq!(script.captures[0].frame, 1);
    let decoder = png::Decoder::new(std::io::BufReader::new(
        std::fs::File::open(accepted).unwrap(),
    ));
    let mut reader = decoder.read_info().unwrap();
    let mut rgb = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut rgb).unwrap();
    assert_eq!(rgb, [255, 0, 0, 0, 0, 255]);
}

#[test]
fn a_cancelled_capture_drops_its_check_without_writing_a_file() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("cancelled.png");
    let called = std::rc::Rc::new(std::cell::Cell::new(false));
    let mut open = window(2, &[], &[]);
    open.capture_files = files(&[(0, &original)]);
    let mut script = WindowScript::new(&open);
    script.next(&tick(0, 10));
    script.requested_with_check(
        3,
        0,
        None,
        Some(failed_check(called.clone(), "cancelled")),
        #[cfg(feature = "test-support")]
        None,
    );

    script
        .delivered(3, &RetainedCaptureOutcome::Cancelled, 0)
        .unwrap();

    assert!(!called.get(), "cancellation must release without checking");
    assert!(!original.exists());
    assert_eq!(frame_of(&script.next(&tick(1, 10))), Some(1));
}

#[test]
fn an_unknown_delivery_does_not_run_or_release_another_requests_check() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("unknown.png");
    let called = std::rc::Rc::new(std::cell::Cell::new(false));
    let mut open = window(1, &[], &[]);
    open.capture_files = files(&[(0, &original)]);
    let mut script = WindowScript::new(&open);
    script.next(&tick(0, 10));
    script.requested_with_check(
        4,
        0,
        None,
        Some(failed_check(called.clone(), "pending")),
        #[cfg(feature = "test-support")]
        None,
    );

    script.delivered(99, &completed(), 0).unwrap();

    assert!(!called.get());
    assert!(!original.exists());
    assert_eq!(script.next(&tick(1, 10)), Turn::Held);
}

#[cfg(feature = "test-support")]
#[test]
fn selected_display_refuses_before_saving_and_preserves_receipt_error_precedence() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("selected.png");
    let mut open = window(1, &[], &[]);
    open.capture_files = files(&[(0, &output)]);
    let points = [[0, 0], [1, 0]];
    for (outcome, mismatch, reason) in [
        (completed(), true, "receipt refused"),
        (RetainedCaptureOutcome::Cancelled, true, "receipt refused"),
        (RetainedCaptureOutcome::Cancelled, false, "not completed"),
        (completed(), false, "no terminal image"),
    ] {
        let mut script = WindowScript::new(&open);
        script.next(&tick(0, 10));
        let called = std::rc::Rc::new(std::cell::Cell::new(false));
        let check = if mismatch {
            failed_check(called.clone(), "receipt refused")
        } else {
            CaptureCheck::new(|| Ok(None))
        };
        script.requested_with_check(
            0,
            0,
            None,
            Some(check),
            Some(super::PendingDisplay {
                generation: 8,
                request: super::DisplayRequest {
                    points,
                    extent: [2, 1],
                },
            }),
        );
        // An unrelated completion cannot consume this request or check its offer.
        script.delivered(1, &outcome, 8).unwrap();
        assert!(!called.get());
        let err = script
            .delivered(0, &outcome, if mismatch { 9 } else { 8 })
            .unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
        assert_eq!(called.get(), mismatch);
        assert!(!output.exists());
        assert!(script.captures.is_empty());
        assert!(script.take_terminal_captures().is_empty());
        assert!(script.take_display_evidence().is_none());
    }
}

#[test]
fn window_text_and_ime_reach_the_host_alongside_pointer_and_focus() {
    use worldrunner_scene_viewer::{KeyCode as Key, LogicalKey, PhysicalKey};
    use worldrunner_world_simulation::{InputPhase, KeyCode, TextInput};
    let commit = RetainedInput::Text(TextInput::Commit("Roma 2".into()));
    assert_eq!(
        forwarded(&commit),
        Some(InputAction::Text(TextInput::Commit("Roma 2".into()))),
        "committed text is forwarded, so a save-name field can be typed into"
    );
    let preedit = RetainedInput::Text(TextInput::Preedit {
        text: "ロ".into(),
        cursor: Some((0, 3)),
    });
    assert!(matches!(
        forwarded(&preedit),
        Some(InputAction::Text(TextInput::Preedit { .. }))
    ));
    assert_eq!(
        forwarded(&RetainedInput::Focused(false)),
        Some(InputAction::Focus(false))
    );

    let _turn = crate::retained_driver::ui_tests::fixture_turn();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut host = crate::retained_driver::ui_tests::booted_fixture_host();
    host.run_slice(&root.join("csharp/PortableFixture/triangle.fixture"))
        .unwrap();
    let open = window(32, &[], &[]);
    let mut script = WindowScript::new(&open);
    let scene = crate::scene_tables::SceneTables::initial_scene(None).unwrap();
    let options = crate::retained_driver::viewer_options(&open);
    let mut viewer = RetainedHost::new(scene, options).unwrap();
    let mut viewer = RetainedEventHost::new(&mut viewer);
    // Play receives the same lowercase name on both sides. Only the physical code differs.
    let key = |name: &str, code, pressed, repeat| RetainedInput::Key {
        key: name.into(),
        logical: LogicalKey::Character(name.into()),
        physical: PhysicalKey::Code(code),
        pressed,
        repeat,
    };
    let mut advance = |script: &mut WindowScript, events: &[RetainedInput]| {
        for event in events {
            let input = RetainedEvent::Input(event.clone());
            script.event(&mut host, &mut viewer, &input).unwrap();
        }
        host.advance(16_000_000, 1_000_000_000).unwrap();
        worldrunner_disunity_ffi::with_native_world(host.world_handle().unwrap(), |world| {
            let input = world.input(InputPhase::Dynamic);
            (input.held.clone(), input.down.clone(), input.up.clone())
        })
        .unwrap()
    };
    let one = |code| BTreeSet::from([KeyCode(code)]);
    let none = BTreeSet::<KeyCode>::new;
    for (name, left, right, left_code, right_code) in [
        ("control", Key::ControlLeft, Key::ControlRight, 306, 305),
        ("shift", Key::ShiftLeft, Key::ShiftRight, 304, 303),
        ("alt", Key::AltLeft, Key::AltRight, 308, 307),
    ] {
        let down = advance(&mut script, &[key(name, left, true, false)]);
        assert_eq!(down, (one(left_code), one(left_code), none()), "{name}");
        let tap = [true, false].map(|pressed| key(name, right, pressed, false));
        let expected = (one(left_code), one(right_code), one(right_code));
        assert_eq!(advance(&mut script, &tap), expected, "{name}");
        let repeats = [left, right].map(|code| key(name, code, true, true));
        assert_eq!(
            advance(&mut script, &repeats),
            (one(left_code), none(), none())
        );
        let both = advance(&mut script, &[key(name, right, true, false)]);
        let pair = BTreeSet::from([KeyCode(left_code), KeyCode(right_code)]);
        assert_eq!(both, (pair, one(right_code), none()));
        let release = advance(&mut script, &[key(name, left, false, false)]);
        assert_eq!(release, (one(right_code), none(), one(left_code)));
        let released = advance(&mut script, &[key(name, right, false, false)]);
        assert_eq!(released, (none(), none(), one(right_code)));
    }
    let scheduled = ScheduledKey {
        frame: 1,
        code: KEY,
        pressed: true,
    };
    let mut scripted = WindowScript::new(&window(2, &[], &[scheduled]));
    let desktop = key("control", Key::ControlRight, true, false);
    let ignored = advance(&mut scripted, &[desktop]);
    assert_eq!(ignored, (none(), none(), none()));
    let layout = key("a", Key::KeyQ, true, false);
    let alt_graph = key("altgraph", Key::AltRight, true, false);
    let typed = advance(&mut script, &[layout, alt_graph]);
    assert_eq!(typed, (one(97), one(97), none()));
    let blur = advance(&mut script, &[RetainedInput::Focused(false)]);
    assert_eq!(blur, (none(), none(), one(97)));
}
