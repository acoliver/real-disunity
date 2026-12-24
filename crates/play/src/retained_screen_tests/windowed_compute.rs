//! A windowed player renders to a texture, dispatches a kernel that reads it and shows the
//! kernel's output texture, both through a script's flush and through the frame path alone.

use super::*;
use crate::GpuWorkReport;
use crate::gpu_player::authored_flush_tests::{material_resources, write_copy_kernel};
use worldrunner_render_program::unity::synthetic::shaders::camera_passes;

const GREEN: [u8; 3] = [0, 255, 0];
const MAGENTA: [u8; 3] = [255, 0, 255];

/// The viewer and driver that play the fixture `portable-authored-{fixture}-v1`, written into
/// `stage`, in `window`.
fn start_compute(fixture: &str, stage: &std::path::Path, window: &PlayerWindow) -> Started {
    write_copy_kernel(stage);
    let request = material_resources(stage, fixture, &camera_passes());
    start_prepared_fixture(request, stage, window)
}

/// Plays the fixture `portable-authored-{fixture}-v1` in a window for four updates and returns the
/// driver after the run with the capture of the last frame.
fn play_compute(fixture: &str) -> (PlayerRetainedDriver, Capture) {
    play_compute_capturing(fixture, 3)
}

/// As [`play_compute`], with the capture of the game frame `frame`.
fn play_compute_capturing(fixture: &str, frame: u64) -> (PlayerRetainedDriver, Capture) {
    let stage = tempfile::tempdir().unwrap();
    let (viewer, mut driver, gpu) = start_compute(fixture, stage.path(), &window(&[frame]));
    run_frames(viewer, &mut driver, gpu);
    let captures = driver.script.finish().unwrap();
    let shown = capture_of(&captures, frame).clone();
    (driver, shown)
}

/// The left half samples the marker half a texture to the right, so it shows the green quad and
/// the magenta clear whether or not the kernel ran.
fn assert_marker_shown(shown: &Capture) {
    assert_eq!(shown.rgb(3, SIZE / 2), GREEN, "the drawn quad");
    assert_eq!(shown.rgb(12, SIZE / 2), MAGENTA, "the clear beside it");
}

/// The right half samples the kernel's output, which the script cleared to blue. The kernel turns
/// a texel green only where the marker holds what the script drew: the first pixel read here
/// samples texels under the drawn quad, the second one under the marker's clear.
fn assert_kernel_output_shown(shown: &Capture) {
    for x in [35, 48] {
        assert_eq!(
            shown.rgb(x, SIZE / 2),
            GREEN,
            "the kernel's output texture at {x}"
        );
    }
}

fn assert_nothing_omitted(report: &GpuWorkReport) {
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert!(
        report.pixel_reads_refused.is_empty(),
        "{:?}",
        report.pixel_reads_refused
    );
}

fn assert_dispatched_once(report: &GpuWorkReport) {
    assert_eq!(report.dispatches, 1, "the dispatch is counted once");
    assert_eq!(report.census["dispatches ran"], 1);
}

#[test]
fn a_windowed_flush_runs_the_dispatch_and_the_window_shows_its_output() {
    let _turn = fixture_turn();
    let (driver, shown) = play_compute("windowed-flush");

    assert_marker_shown(&shown);
    assert_kernel_output_shown(&shown);
    let report = driver.gpu.report();
    assert_nothing_omitted(&report);
    assert_eq!(report.flushes, 1);
    assert_eq!(report.buffers_written, 1);
    assert_eq!(report.pixel_reads, 1);
    assert_dispatched_once(&report);
}

#[test]
fn a_windowed_frame_runs_the_dispatch_before_a_later_frame_shows_its_output() {
    let _turn = fixture_turn();
    let (driver, shown) = play_compute("windowed-frame");

    assert_marker_shown(&shown);
    let report = driver.gpu.report();
    assert_nothing_omitted(&report);
    assert_eq!(
        report.dispatches, 1,
        "the script's dispatch reached the player"
    );
    assert_kernel_output_shown(&shown);
}

#[test]
fn a_windowed_frame_shows_the_output_of_a_dispatch_from_its_own_update() {
    let _turn = fixture_turn();
    // Frame 0 is the update that dispatches and draws the output to the screen.
    let (driver, shown) = play_compute_capturing("windowed-same-frame", 0);

    assert_marker_shown(&shown);
    assert_kernel_output_shown(&shown);
    let report = driver.gpu.report();
    assert_nothing_omitted(&report);
    assert_eq!(report.flushes, 1);
    assert_dispatched_once(&report);
}

#[test]
fn a_later_frame_without_a_dispatch_does_not_flush() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let (mut viewer, mut driver, _) = start_compute("windowed-frame", stage.path(), &window(&[]));

    step_frame(&mut viewer, &mut driver, 0).unwrap();
    let flushed = driver.gpu.report().flushes;
    assert_eq!(flushed, 1, "the frame with the dispatch");
    for frame in 1..FRAMES {
        step_frame(&mut viewer, &mut driver, frame).unwrap();
    }

    let report = driver.gpu.report();
    assert!(report.frames_with_work > 0, "a later frame draws");
    assert_eq!(report.flushes, flushed);
    assert_nothing_omitted(&report);
}

#[test]
fn a_terminal_frame_with_a_pending_dispatch_is_refused() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let (mut viewer, mut driver, _) =
        start_compute("windowed-same-frame", stage.path(), &window(&[0]));
    driver.terminal_frame = Some(0);

    let error = step_frame(&mut viewer, &mut driver, 0)
        .expect_err("the terminal packet cannot run the dispatch");

    assert!(error.to_string().contains("pending dispatch"), "{error}");
    assert_eq!(driver.gpu.report().flushes, 0);
}
