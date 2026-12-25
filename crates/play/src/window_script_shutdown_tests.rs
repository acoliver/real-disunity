//! Which cancelled captures a script names once the viewer has shut down.

use super::tests::completed;
use super::*;
use crate::session_e2e_tests::{queue_settings, refuse_unseen};

/// A script that played its five frames and asked for the last one as request 1.
fn script_awaiting_frame_4(capture_files: Vec<(u64, PathBuf)>) -> WindowScript {
    let step = Duration::from_millis(10);
    let mut script = WindowScript::new(&PlayerWindow {
        title: "shutdown".into(),
        size: [8, 4],
        fixed_dt: Some(step),
        max_frames: Some(5),
        capture_frames: [4].into(),
        capture_files,
        keys: Vec::new(),
        pointer_events: Vec::new(),
    });
    for _ in 0..5 {
        script.scheduled_turn(step);
    }
    script.requested(1, 4);
    script
}

fn cancel(script: &mut WindowScript, id: u64, generation: u64) {
    script
        .receive_capture(id, &RetainedCaptureOutcome::Cancelled, generation)
        .unwrap();
}

fn report(script: &mut WindowScript) -> String {
    script.finish().unwrap_err().to_string()
}

#[test]
fn a_capture_without_a_file_cancelled_at_shutdown_is_named() {
    let mut script = script_awaiting_frame_4(Vec::new());
    cancel(&mut script, 1, 0);
    script.shut_down();
    assert_eq!(
        report(&mut script),
        "1 requested frames were not captured: frame 4 cancelled at shutdown"
    );
}

#[test]
fn a_capture_with_a_file_cancelled_at_shutdown_is_listed_once() {
    let mut script = script_awaiting_frame_4(vec![(4, "last.png".into())]);
    cancel(&mut script, 1, 0);
    script.shut_down();
    assert_eq!(
        report(&mut script),
        "1 requested frames were not captured: frame 4 to last.png"
    );
}

#[test]
fn a_cancelled_capture_without_a_shutdown_lets_the_run_finish() {
    let mut script = script_awaiting_frame_4(Vec::new());
    cancel(&mut script, 1, 0);
    assert!(script.finish().unwrap().is_empty());
}

#[test]
fn a_refused_frame_keeps_its_wording_and_is_listed_once() {
    let mut script = script_awaiting_frame_4(Vec::new());
    script.settings_refused(1);
    cancel(&mut script, 1, 1);
    // A second capture of the refused frame is still outstanding when the viewer shuts down.
    script.requested(2, 4);
    cancel(&mut script, 2, 0);
    script.shut_down();
    assert_eq!(
        report(&mut script),
        "1 requested frames were not captured: frame 4 cancelled after settings refusal"
    );
}

/// Asks for frame 4 again as request 2 and delivers it, then shuts down.
fn complete_a_second_request(script: &mut WindowScript) {
    script.requested(2, 4);
    script.receive_capture(2, &completed(), 0).unwrap();
    script.shut_down();
}

#[test]
fn a_refused_capture_that_completes_when_asked_again_is_not_lost() {
    let mut script = script_awaiting_frame_4(Vec::new());
    script.settings_refused(1);
    cancel(&mut script, 1, 1);
    complete_a_second_request(&mut script);
    let kept = script.finish().expect("frame 4 was captured");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].frame, 4);
}

#[test]
fn a_withdrawn_capture_that_completes_when_asked_again_is_not_lost() {
    let mut script = script_awaiting_frame_4(Vec::new());
    cancel(&mut script, 1, 0);
    complete_a_second_request(&mut script);
    let kept = script.finish().expect("frame 4 was captured");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].frame, 4);
}

#[test]
fn a_scripted_capture_of_a_refused_generation_is_asked_for_after_the_refusal() {
    let step = Duration::from_millis(10);
    let window = PlayerWindow {
        title: "refusal".into(),
        size: [8, 4],
        fixed_dt: Some(step),
        max_frames: Some(1),
        capture_frames: [0].into(),
        capture_files: Vec::new(),
        keys: Vec::new(),
        pointer_events: Vec::new(),
    };
    let mut script = WindowScript::new(&window);
    let mut viewer = RetainedHost::new(
        crate::scene_tables::SceneTables::initial_scene(None).unwrap(),
        crate::retained_driver::viewer_options(&window),
    )
    .unwrap();
    script.scheduled_turn(step);
    let refusal = refuse_unseen(&mut viewer);
    let RetainedEvent::SettingsRefused { generation, .. } = refusal else {
        panic!("expected a refusal: {refusal:?}");
    };

    script
        .request_capture(&mut viewer)
        .expect("the request waits for the refusal");
    assert!(script.pending.is_empty());
    assert!(!script.finished(), "frame 0 is still to be captured");

    script.settings_refused(generation);
    queue_settings(&mut viewer);
    script.request_capture(&mut viewer).unwrap();
    let frames: Vec<u64> = script.pending.values().map(|asked| asked.frame).collect();
    assert_eq!(frames, [0]);
}

#[test]
fn a_scripted_capture_completes_on_the_restored_generation_without_another_edit() {
    let step = Duration::from_millis(10);
    let window = PlayerWindow {
        title: "refusal".into(),
        size: [8, 4],
        fixed_dt: Some(step),
        max_frames: Some(1),
        capture_frames: [0].into(),
        capture_files: Vec::new(),
        keys: Vec::new(),
        pointer_events: Vec::new(),
    };
    let mut script = WindowScript::new(&window);
    let mut viewer = RetainedHost::new(
        crate::scene_tables::SceneTables::initial_scene(None).unwrap(),
        crate::retained_driver::viewer_options(&window),
    )
    .unwrap();
    script.scheduled_turn(step);
    let refusal = refuse_unseen(&mut viewer);
    let RetainedEvent::SettingsRefused { generation, .. } = refusal else {
        panic!("expected a refusal: {refusal:?}");
    };

    script
        .request_capture(&mut viewer)
        .expect("the request waits for the refusal");
    assert!(script.pending.is_empty());
    assert!(!script.finished(), "frame 0 is still to be captured");

    script.settings_refused(generation);
    script.request_capture(&mut viewer).unwrap();
    let asked: Vec<_> = script.pending.keys().copied().collect();
    assert_eq!(asked.len(), 1, "asked again without another edit");
    script.receive_capture(asked[0], &completed(), 0).unwrap();
    script.shut_down();
    let kept = script.finish().expect("frame 0 was captured");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].frame, 0);
}
