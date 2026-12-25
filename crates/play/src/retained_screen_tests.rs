//! The windowed player shows the game's own frame: the screen texture the player's GPU work drew
//! into covers the stock scene, with no copy through the CPU.
//!
//! The tests play the portable screen fixture, whose script clears the screen to yellow with a
//! command buffer, so the window shows that frame. They need a GPU adapter (lavapipe in CI), and
//! the colours use the channel values 0 and 1, which stay the same through every colour-space encoding. Which way up
//! the screen shows and that the UI draws over it are the viewer's and compositor's tests.

use super::ui_tests::{fixture_config, fixture_turn};
use super::*;
use std::{path::PathBuf, sync::Arc, time::Instant};

use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_scene_viewer::{RetainedInput, SharedGpu, WheelDelta};

use crate::GpuLaunch;
use crate::PreparedPlayer;
use crate::gpu_device::{SharedDevice, headless};
use crate::player::window_gpu;

#[path = "retained_screen_tests/camera_canvas.rs"]
mod camera_canvas;
#[path = "retained_screen_tests/camera_stack.rs"]
mod camera_stack;
#[path = "retained_screen_tests/mesh_reuse.rs"]
mod mesh_reuse;
#[path = "retained_screen_tests/offscreen_refusal.rs"]
mod offscreen_refusal;
#[path = "retained_screen_tests/settings.rs"]
mod settings;
#[path = "retained_screen_tests/stock_scene.rs"]
mod stock_scene;
#[path = "retained_screen_tests/windowed_compute.rs"]
mod windowed_compute;
#[path = "retained_screen_tests/world_canvas.rs"]
mod world_canvas;
#[path = "retained_screen_tests/world_sprite.rs"]
mod world_sprite;

fn stage_fixture(
    file: &str,
    resources: &serde_json::Value,
    shaders: Vec<worldrunner_unity_serialized::write::ObjectData>,
) -> (tempfile::TempDir, PathBuf) {
    use crate::shader_fixture::{SHADER_FILE, write_objects};

    let stage = tempfile::tempdir().unwrap();
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../csharp/PortableFixture")
        .join(file);
    let request = stage.path().join(file);
    std::fs::copy(source, &request).unwrap();
    write_objects(stage.path(), SHADER_FILE, shaders);
    std::fs::write(stage.path().join("resources.json"), resources.to_string()).unwrap();
    (stage, request)
}

const SIZE: u32 = 64;
/// The game frames a window of the screen fixture plays, the last of which is captured.
const FRAMES: u64 = 4;
const YELLOW: [u8; 3] = [255, 255, 0];

pub(super) fn window(capture_frames: &[u64]) -> PlayerWindow {
    PlayerWindow {
        title: "windowless screen".into(),
        size: [SIZE, SIZE],
        fixed_dt: Some(Duration::from_millis(16)),
        max_frames: Some(FRAMES),
        capture_frames: capture_frames.iter().copied().collect(),
        capture_files: Vec::new(),
        keys: vec![],
        pointer_events: Vec::new(),
    }
}

/// Runs `driver` in the windowless viewer, on `gpu`'s device, until its script closes the
/// session. Returns how many submissions each submitted frame made through `authority`, the
/// authority of that device.
fn run_frames(
    viewer: RetainedHost,
    driver: &mut PlayerRetainedDriver,
    (gpu, authority): (SharedGpu, SubmissionAuthority),
) -> Vec<u64> {
    let mut run = viewer.windowless(driver, Some(gpu)).unwrap();
    let deadline = Instant::now() + Duration::from_mins(1);
    let mut submissions = Vec::new();
    while !run.is_closed() {
        let drawn_before = run.drawn_frames();
        let before = authority.submitted_serial();
        // An update window ends only once its frame has been drawn. `frame()` can return
        // before that, so `frame_settled()` keeps the frame in this window.
        while !run.is_closed() {
            if run.frame_settled().unwrap() || run.is_closed() {
                break;
            }
            assert!(Instant::now() < deadline, "frame admission timed out");
            run.poll_settled().unwrap();
            std::thread::yield_now();
        }
        if !run.is_closed() {
            run.poll().unwrap();
        }
        if run.drawn_frames() > drawn_before {
            submissions.push(authority.submitted_serial() - before);
        }
        assert!(Instant::now() < deadline, "the run timed out");
    }
    run.shutdown().unwrap();
    submissions
}

fn capture_of(captures: &[Capture], frame: u64) -> &Capture {
    captures
        .iter()
        .find(|capture| capture.frame == frame)
        .unwrap_or_else(|| panic!("no capture of frame {frame}"))
}

/// Plays the screen fixture in a window for four updates, capturing the first and last. Returns the
/// driver after the run and the submissions each update made.
fn play_screen_fixture() -> (PlayerRetainedDriver, Vec<u64>) {
    play_fixture("screen.fixture")
}

type Started = (
    RetainedHost,
    PlayerRetainedDriver,
    (SharedGpu, SubmissionAuthority),
);

/// The viewer and driver that play `request`, a portable fixture, in `window`, with the GPU they
/// run on.
fn start_fixture(request: &str, window: &PlayerWindow) -> Started {
    let data = tempfile::tempdir().unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    start_prepared_fixture(
        root.join("csharp/PortableFixture").join(request),
        data.path(),
        window,
    )
}

fn start_prepared_fixture(
    request: PathBuf,
    data: &std::path::Path,
    window: &PlayerWindow,
) -> Started {
    let prepared = PreparedPlayer {
        config: fixture_config(),
        request,
        data: data.to_owned(),
        screen: None,
        gpu: GpuLaunch::default(),
    };
    let (mut shared, options) = headless::shared([SIZE, SIZE]);
    let gpu = window_gpu(
        &prepared.data,
        &prepared.gpu,
        &mut SharedDevice {
            gpu: &mut shared,
            options: &options,
        },
    )
    .expect("the test needs a GPU adapter");
    let authority = headless::authority(&mut shared, &options);
    let (viewer, driver) = start_window(&prepared, window, options, gpu).unwrap();
    (viewer, driver, (shared, authority))
}

fn play_fixture(request: &str) -> (PlayerRetainedDriver, Vec<u64>) {
    let (viewer, mut driver, gpu) = start_fixture(request, &window(&[0, 3]));
    let submissions = run_frames(viewer, &mut driver, gpu);
    (driver, submissions)
}

#[test]
fn max_frames_one_records_only_the_window_that_draws_its_frame() {
    let _turn = fixture_turn();
    let mut settings = window(&[]);
    settings.max_frames = Some(1);
    let (viewer, mut driver, gpu) = start_fixture("screen.fixture", &settings);

    let submissions = run_frames(viewer, &mut driver, gpu);

    assert_eq!(submissions, [1]);
}

#[test]
fn the_window_shows_the_screen_a_script_cleared_over_the_stock_scene() {
    let _turn = fixture_turn();
    let (mut driver, submissions) = play_screen_fixture();
    let captures = driver.script.finish().unwrap();

    for frame in [0, 3] {
        let capture = capture_of(&captures, frame);
        for y in 0..SIZE {
            for x in 0..SIZE {
                assert_eq!(capture.rgb(x, y), YELLOW, "frame {frame} at {x},{y}");
            }
        }
    }
    let gpu = &driver.gpu;
    let screen = gpu
        .game_screen()
        .expect("the screen is offered to the viewer");
    assert_eq!(
        (screen.texture().width(), screen.texture().height()),
        (SIZE, SIZE),
        "the window's size"
    );
    assert_eq!(
        gpu.drawn_screen(),
        Some(0),
        "the update that carries the script's clears drew into the screen"
    );
    let report = gpu.report();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(
        submissions[0], submissions[2],
        "the update that carries the script's clears is one submission, as an update with no work is"
    );
}

#[test]
fn first_update_after_resize_flushes_into_resized_screen() {
    let _turn = fixture_turn();
    let data = tempfile::tempdir().unwrap();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let prepared = PreparedPlayer {
        config: fixture_config(),
        request: root.join("csharp/PortableFixture/resize-flush.fixture"),
        data: data.path().to_owned(),
        screen: None,
        gpu: GpuLaunch::default(),
    };
    let (mut shared, options) = headless::shared([SIZE, SIZE]);
    let gpu = window_gpu(
        &prepared.data,
        &prepared.gpu,
        &mut SharedDevice {
            gpu: &mut shared,
            options: &options,
        },
    )
    .expect("the test needs a GPU adapter");
    let (mut viewer, mut driver) = start_window(&prepared, &window(&[]), options, gpu).unwrap();

    let resized = [SIZE * 2, SIZE];
    viewer.input(RetainedInput::Resized(resized));
    driver
        .step(
            &mut viewer,
            &RetainedTick {
                frame: 0,
                elapsed: Duration::ZERO,
                dt: Duration::from_millis(16),
            },
        )
        .unwrap();

    let screen = driver
        .gpu
        .game_screen()
        .expect("the first update's readback flush must write the resized screen");
    assert_eq!(
        (screen.texture().width(), screen.texture().height()),
        (resized[0], resized[1]),
        "the first update after resize must offer a screen at the current window size"
    );
    assert!(
        screen.submitted(),
        "the managed readback flushed the screen write"
    );
}

fn step_frame(
    viewer: &mut RetainedHost,
    driver: &mut PlayerRetainedDriver,
    frame: u64,
) -> Result<(), PlayError> {
    driver.step(
        viewer,
        &RetainedTick {
            frame,
            elapsed: Duration::ZERO,
            dt: Duration::from_millis(16),
        },
    )
}

#[test]
fn accepted_prepared_frame_reuses_its_plan_until_resize() {
    let _turn = fixture_turn();
    let mut asked = window(&[]);
    asked.max_frames = Some(6);
    let (mut viewer, mut driver, _) = start_fixture("idle.fixture", &asked);
    assert!(
        driver.accepted_base.is_none(),
        "startup probe is not accepted"
    );

    step_frame(&mut viewer, &mut driver, 0).unwrap();
    step_frame(&mut viewer, &mut driver, 1).unwrap();
    let before = Arc::clone(
        driver
            .accepted_base
            .as_ref()
            .expect("frame 1 accepted")
            .plan(),
    );
    step_frame(&mut viewer, &mut driver, 2).unwrap();
    let consecutive = driver.accepted_base.as_ref().expect("frame 2 accepted");
    assert!(
        Arc::ptr_eq(&before, consecutive.plan()),
        "consecutive real advances reuse the accepted prepared plan"
    );

    let resized = [SIZE * 2, SIZE];
    viewer.input(RetainedInput::Resized(resized));
    assert_eq!(viewer.size(), resized, "resize changes the viewer viewport");
    step_frame(&mut viewer, &mut driver, 3).unwrap();
    let replacement = driver
        .accepted_base
        .as_ref()
        .expect("frame 3 at resized viewport accepted");
    assert_eq!(driver.size, resized, "driver uses the resized viewport");
    assert!(!Arc::ptr_eq(&before, replacement.plan()));
    let resized_plan = Arc::clone(replacement.plan());
    step_frame(&mut viewer, &mut driver, 4).unwrap();
    assert!(Arc::ptr_eq(
        &resized_plan,
        driver
            .accepted_base
            .as_ref()
            .expect("frame 4 accepted")
            .plan(),
    ));
}

#[test]
fn refused_resized_candidate_keeps_the_old_accepted_base_and_does_not_queue_capture() {
    let _turn = fixture_turn();
    let mut asked = window(&[1]);
    asked.max_frames = Some(3);
    let (mut viewer, mut driver, _) = start_fixture("screen.fixture", &asked);

    step_frame(&mut viewer, &mut driver, 0).unwrap();
    let accepted = Arc::clone(
        driver
            .accepted_base
            .as_ref()
            .expect("frame 0 accepted")
            .plan(),
    );
    let resized = [SIZE * 2, SIZE];
    viewer.input(RetainedInput::Resized(resized));
    assert_eq!(
        viewer.size(),
        resized,
        "the candidate uses a distinct viewport"
    );
    driver.navigation.accept(
        &RetainedInput::Wheel(WheelDelta::Lines([0.0, 1.0])),
        driver.size,
    );
    driver.publication.invalidate_lens_for_test();

    let error = step_frame(&mut viewer, &mut driver, 1)
        .expect_err("the viewer refuses the invalid camera in the resized candidate");
    assert!(
        error.to_string().contains("the camera is not accepted:"),
        "unexpected refusal: {error}"
    );
    assert_eq!(
        driver.size, resized,
        "the refused candidate had the new viewport"
    );
    assert!(Arc::ptr_eq(
        &accepted,
        driver
            .accepted_base
            .as_ref()
            .expect("refusal preserves the prior accepted base")
            .plan(),
    ));
    assert_eq!(
        driver.script.due_capture(),
        Some(1),
        "the refused frame's capture was not queued"
    );
}

#[test]
fn a_canvas_quad_over_a_render_texture_a_script_cleared_shows_it_in_the_window() {
    let _turn = fixture_turn();
    let (mut driver, _) = play_fixture("ui-target-draw.fixture");
    let captures = driver.script.finish().unwrap();

    let shown = capture_of(&captures, 3);
    assert_eq!(
        shown.rgb(32, 32),
        YELLOW,
        "the quad shows the cleared texture"
    );
    assert_eq!(shown.rgb(18, 46), YELLOW, "the quad's corner");
    assert_ne!(
        shown.rgb(4, 4),
        YELLOW,
        "outside the quad is the stock scene"
    );
    let report = driver.gpu.report();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
}

#[test]
fn a_capture_is_in_its_file_once_its_frame_is_delivered_and_before_the_run_ends() {
    let _turn = fixture_turn();
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("frame0.png");
    let mut asked = window(&[]);
    asked.capture_files = vec![(0, file.clone())];
    let (viewer, mut driver, (gpu, _)) = start_fixture("screen.fixture", &asked);
    let mut run = viewer.windowless(&mut driver, Some(gpu)).unwrap();
    let deadline = Instant::now() + Duration::from_mins(1);
    let mut written_while_running = false;

    while !run.is_closed() {
        if !run.frame().unwrap() {
            std::thread::yield_now();
        }
        if !run.is_closed() {
            run.poll().unwrap();
        }
        written_while_running |= !run.is_closed() && file.exists();
        assert!(Instant::now() < deadline, "the run timed out");
    }
    run.shutdown().unwrap();

    assert!(
        written_while_running,
        "the file of frame 0 appeared only when the run of {FRAMES} frames ended"
    );
    assert!(file.exists());
}

fn lighting_resource_plan() -> serde_json::Value {
    serde_json::json!({
        "entries": [
            {"path": "fixture/gbuffer", "class": "Material", "asset": 1},
            {"path": "fixture/lighting", "class": "Material", "asset": 3}
        ],
        "assets": [
            {
                "type": "Shader", "name": "fixture/gbuffer-shader", "render_queue": 2000,
                "pass_count": 1, "pass_names": [""], "subshader_count": 1,
                "tags": [], "fallback": "", "file": crate::shader_fixture::SHADER_FILE,
                "path_id": crate::shader_fixture::MRT_ID
            },
            {
                "type": "Material", "name": "fixture/gbuffer", "shader": 0,
                "render_queue": 2000, "keywords": [], "tags": [], "disabled_passes": [],
                "floats": [], "ints": [], "colors": [], "textures": []
            },
            {
                "type": "Shader", "name": "fixture/lighting-shader", "render_queue": 2000,
                "pass_count": 1, "pass_names": [""], "subshader_count": 1,
                "tags": [], "fallback": "", "file": crate::shader_fixture::SHADER_FILE,
                "path_id": crate::shader_fixture::COMBINER_ID
            },
            {
                "type": "Material", "name": "fixture/lighting", "shader": 2,
                "render_queue": 2000, "keywords": [], "tags": [], "disabled_passes": [],
                "floats": [], "ints": [], "colors": [], "textures": []
            }
        ]
    })
}

#[test]
fn selected_authored_lighting_draw_is_refused_before_capture() {
    let _turn = fixture_turn();
    let directory = tempfile::tempdir().unwrap();
    let request = directory.path().join("authored-lighting.fixture");
    let resources = directory.path().join("resources.json");
    let data = directory.path().join("player-data");
    let output = directory.path().join("frame0.png");

    std::fs::write(&request, "portable-authored-lighting-v1\n").unwrap();
    crate::shader_fixture::write_objects(
        &data,
        crate::shader_fixture::SHADER_FILE,
        crate::shader_fixture::executable_objects().into(),
    );
    let plan = lighting_resource_plan();
    std::fs::write(&resources, serde_json::to_vec(&plan).unwrap()).unwrap();

    let prepared = PreparedPlayer {
        config: fixture_config(),
        request,
        data,
        screen: None,
        gpu: crate::GpuLaunch::default(),
    };
    let window = PlayerWindow {
        title: "authored lighting ancestry".into(),
        size: [SIZE, SIZE],
        fixed_dt: Some(Duration::from_millis(16)),
        max_frames: Some(1),
        capture_frames: [0].into_iter().collect(),
        capture_files: vec![(0, output.clone())],
        keys: vec![],
        pointer_events: Vec::new(),
    };

    match play_player_windowless_terminal(&prepared, &window, 0) {
        Err(PlayError::Invalid(reason)) => assert_eq!(
            reason,
            concat!(
                "driver failed: frame 0: frame refused by the GPU: ",
                "terminal writer has no verified clear/copy ancestry"
            )
        ),
        Err(error) => panic!("expected the selected build's ancestry refusal, got {error}"),
        Ok(_) => panic!("the authored lighting draw unexpectedly passed terminal ancestry"),
    }
    assert!(
        !output.try_exists().unwrap(),
        "a refused frame must not write its capture"
    );
}
