//! Which cancelled captures a script names once the viewer has shut down.

use super::*;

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
