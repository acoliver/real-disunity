#[path = "camera_split.rs"]
mod camera_split;

use super::*;
use crate::shader_fixture::{SHADER_FILE, executable_shader, write_objects};
use worldrunner_render_program::unity::synthetic::shaders::{
    ALBEDO, POSITION_AND_UV, TINT, camera_pass_reading,
};
use worldrunner_render_program::unity::synthetic::{PassSpec, shader, shaders};
use worldrunner_scene_viewer::entry_observation::{
    ColorTarget, ComposedCapture, Observation, PassSlot, Recording, observe,
};

const BLACK: [u8; 3] = [0, 0, 0];
const MAGENTA: [u8; 3] = [255, 0, 255];

fn fixture(stage: &std::path::Path, kind: &str) -> PathBuf {
    let sample = ALBEDO.replace(
        "position.xy * draw.place.xy + draw.place.zw, position.z",
        "(uv * 2.0 - 1.0) * draw.place.xy + draw.place.zw, 0.0",
    );
    let mut params = shaders::albedo_parameters();
    params.bindings[2].name = "_CanvasGrab".into();
    let mut sample = shaders::no_cull(shader(
        &[],
        &[PassSpec {
            tags: vec![],
            variants: vec![shaders::variant(&[], &sample, "fs_shifted", params)],
        }],
    ));
    if kind == "portable-camera-canvas-binding-v1" {
        use worldrunner_unity_serialized::shader::ShaderProperty;

        sample.shader.parsed.properties.push(ShaderProperty {
            name: "_CanvasGrab".into(),
            description: "required grab".into(),
            attributes: Vec::new(),
            kind: 4,
            flags: 0,
            default_value: [0.; 4],
            default_texture: String::new(),
            texture_dimension: 2,
        });
    }
    let paint = camera_pass_reading(TINT, &POSITION_AND_UV);
    write_objects(
        stage,
        SHADER_FILE,
        vec![
            executable_shader(7110, &paint),
            executable_shader(7111, &sample),
        ],
    );
    let mut assets = Vec::new();
    let mut entries = Vec::new();
    for (name, id) in [
        ("fixture/canvas-paint", 7110),
        ("fixture/canvas-sample", 7111),
    ] {
        let shader = assets.len();
        entries.push(serde_json::json!({"path": name, "class": "Material", "asset": shader + 1}));
        assets.extend([
            serde_json::json!({"type": "Shader", "name": format!("{name}-shader"), "render_queue": 3000,
                "pass_count": 1, "pass_names": [""], "subshader_count": 1,
                "tags": [], "fallback": "", "file": SHADER_FILE, "path_id": id}),
            serde_json::json!({"type": "Material", "name": name, "shader": shader, "render_queue": 3000,
                "keywords": [], "tags": [], "disabled_passes": [], "floats": [], "ints": [], "colors": [], "textures": []}),
        ]);
    }
    let resources = serde_json::json!({"entries": entries, "assets": assets});
    std::fs::write(stage.join("resources.json"), resources.to_string()).unwrap();
    let request = stage.join("camera-canvas.fixture");
    std::fs::write(&request, kind).unwrap();
    request
}

fn check_pixels(image: &Capture, fresh: bool) {
    let a = if fresh { [255, 0, 0] } else { BLACK };
    let b = if fresh { [0, 255, 0] } else { [0, 0, 255] };
    assert_eq!(image.rgb(30, 2), MAGENTA, "untouched screen sentinel");
    assert_eq!(
        image.rgb(8, 55),
        BLACK,
        "A's following scissored screen draw sees the reset"
    );
    assert_eq!(
        image.rgb(24, 55),
        BLACK,
        "B's following scissored screen draw sees the reset"
    );
    assert_eq!(
        image.rgb(8, 62),
        if fresh { a } else { MAGENTA },
        "red grab probe only runs in the first frame"
    );
    assert_eq!(
        image.rgb(24, 62),
        b,
        "host probe confirms B's current grab before the canvas list draw"
    );
    assert_eq!(image.rgb(50, 25), BLACK, "overlay samples frame-end black");
    assert_eq!(image.rgb(30, 25), b, "B samples its own current grab");
    assert_eq!(
        image.rgb(24, 25),
        b,
        "B overlaps A at its higher sort position"
    );
    assert_eq!(
        image.rgb(12, 25),
        a,
        "A samples its grab, or black when its draw follows the reset"
    );
}

#[test]
fn camera_canvas_samples_its_grab_at_the_authored_draw_position() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = fixture(stage.path(), "portable-camera-canvas-v1");
    let settings = window(&[0, 1]);
    let (viewer, mut driver, gpu) = start_prepared_fixture(request, stage.path(), &settings);
    let trace = observe(|| {
        for submissions in run_frames(viewer, &mut driver, gpu) {
            assert_eq!(submissions, 1);
        }
    });
    let report = driver.gpu.report();
    assert!(
        report.failures.is_empty() && report.errors.is_empty(),
        "{:?} {:?} {:?}",
        report.failures,
        report.errors,
        report.examples
    );
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    let captures = driver.script.finish().unwrap();
    assert_eq!(trace.captures.len(), 2);
    for (index, capture) in trace.captures.iter().enumerate() {
        assert_authored_camera_canvas_frame(&trace, &captures, index, capture);
    }
}

fn assert_authored_camera_canvas_frame(
    trace: &Observation,
    captures: &[Capture],
    index: usize,
    capture: &ComposedCapture,
) {
    assert!(capture.ticket.is_complete());
    let draws = authored_draws(trace, capture);
    let expected = expected_authored_draws(index);
    eprintln!("composed frame {index} draw order: {draws:?}");
    check_pixels(&captures[index], index == 0);
    assert_eq!(draws, expected);
}

fn authored_draws(
    trace: &Observation,
    capture: &ComposedCapture,
) -> Vec<(&'static str, ColorTarget)> {
    trace
        .recordings
        .iter()
        .filter(|r| r.frame.same_transaction(&capture.frame))
        .filter_map(|r| match &r.recording {
            Recording::Draw {
                workload,
                entry,
                color_targets,
            } => {
                assert_eq!(entry.unwrap().slot(), PassSlot::GameProgram);
                assert_eq!(color_targets.len(), 1);
                Some((workload.stage.name, color_targets[0]))
            }
            _ => None,
        })
        .collect()
}

fn expected_authored_draws(index: usize) -> Vec<(&'static str, ColorTarget)> {
    let scratch = authored_target(SIZE);
    let screen = authored_target(SIZE);
    let mut expected = vec![
        authored_target(8),
        screen,
        scratch,
        screen,
        authored_target(12),
        screen,
        scratch,
        screen,
        scratch,
    ];
    if index == 1 {
        expected.drain(..2); // A consumed an empty transparent list and did not produce a grab.
    }
    expected
}

fn authored_target(size: u32) -> (&'static str, ColorTarget) {
    (
        "offscreen list",
        ColorTarget {
            extent: [size; 2],
            levels: 1,
        },
    )
}

fn expected_authored_targets(index: usize, scratch: ColorTarget) -> Vec<(bool, ColorTarget)> {
    let square = |size| ColorTarget {
        extent: [size; 2],
        levels: 1,
    };
    let mut expected = vec![
        (false, square(8)),
        (false, square(SIZE)),
        (true, scratch),
        (true, square(SIZE)),
        (true, square(12)),
        (true, square(SIZE)),
        (true, scratch),
        (true, square(SIZE)),
        (true, scratch),
    ];
    if index == 1 {
        expected.drain(..2);
    }
    expected
}

#[test]
fn camera_canvas_survives_a_synchronous_flush_at_its_list_draw() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = fixture(stage.path(), "portable-camera-canvas-flush-v1");
    let mut settings = window(&[0, 1]);
    settings.max_frames = Some(2);
    let (viewer, mut driver, gpu) = start_prepared_fixture(request, stage.path(), &settings);
    let trace = observe(|| {
        run_frames(viewer, &mut driver, gpu);
    });
    let captures = driver.script.finish().unwrap();
    assert_eq!(
        captures[0].rgb(12, 25),
        [255, 0, 0],
        "A must sample its pre-flush grab at its list draw"
    );
    assert_eq!(trace.captures.len(), 2);
    let scratch = ColorTarget {
        extent: [SIZE; 2],
        levels: 1,
    };
    let recorded: Vec<_> = trace
        .recordings
        .iter()
        .filter(|r| matches!(r.recording, Recording::Draw { .. }))
        .collect();
    let mut transactions = recorded.chunk_by(|a, b| a.frame.same_transaction(&b.frame));
    for (index, capture) in trace.captures.iter().enumerate() {
        check_pixels(&captures[index], index == 0);
        assert!(capture.ticket.is_complete());
        // On the second frame A's empty list leaves no draws in the prefix.
        let prefix = if index == 0 {
            transactions.next().unwrap()
        } else {
            &[]
        };
        let suffix = transactions.next().unwrap();
        let draws: Vec<_> = prefix
            .iter()
            .chain(suffix)
            .map(|record| {
                let Recording::Draw {
                    color_targets,
                    entry,
                    ..
                } = &record.recording
                else {
                    unreachable!("filtered draw recordings");
                };
                assert_eq!(entry.unwrap().slot(), PassSlot::GameProgram);
                assert_eq!(color_targets.len(), 1);
                (
                    record.frame.same_transaction(&capture.frame),
                    color_targets[0],
                )
            })
            .collect();
        assert_eq!(
            draws,
            expected_authored_targets(index, scratch),
            "frame {index}"
        );
    }
    assert!(transactions.next().is_none());
}

#[test]
fn camera_canvas_uses_the_last_matching_transparent_draw_before_the_overlay_camera() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = fixture(stage.path(), "portable-camera-canvas-overlay-v1");
    let mut settings = window(&[0]);
    settings.max_frames = Some(1);
    let (viewer, mut driver, gpu) = start_prepared_fixture(request, stage.path(), &settings);
    let trace = observe(|| {
        for submissions in run_frames(viewer, &mut driver, gpu) {
            assert_eq!(submissions, 1);
        }
    });
    let report = driver.gpu.report();
    assert!(report.errors.is_empty(), "{:?}", report.examples);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    let captures = driver.script.finish().unwrap();
    let image = &captures[0];
    assert_eq!(
        image.rgb(12, 25),
        [255, 0, 0],
        "A samples the grab bound after the first transparent draw"
    );
    assert_eq!(
        image.rgb(24, 25),
        [0, 255, 0],
        "the overlay samples B's grab at the last UI overlay-list draw"
    );
    assert_eq!(image.rgb(24, 62), [0, 255, 0], "B's scene draw ran");
    let draw_extents: Vec<_> = trace
        .recordings
        .iter()
        .filter_map(|r| match &r.recording {
            Recording::Draw { color_targets, .. } => Some(color_targets[0].extent),
            _ => None,
        })
        .collect();
    let screen = [SIZE; 2];
    let scratch = [SIZE; 2];
    assert_eq!(
        draw_extents,
        [
            [8; 2], screen, scratch, screen, [12; 2], screen, scratch, screen
        ]
    );
}

#[test]
fn camera_canvas_cull_mask_must_include_the_root_layer() {
    check_missing_placement("portable-camera-canvas-mask-v1");
}

#[test]
fn camera_canvas_renderer_list_must_include_the_material_queue() {
    check_missing_placement("portable-camera-canvas-queue-v1");
}

#[test]
fn missing_camera_canvas_placement_rejects_the_retained_capture() {
    check_missing_placement("portable-camera-canvas-missing-v1");
}

fn check_missing_placement(kind: &str) {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let prepared = PreparedPlayer {
        config: fixture_config(),
        request: fixture(stage.path(), kind),
        data: stage.path().to_owned(),
        screen: None,
        gpu: GpuLaunch::default(),
    };
    let mut settings = window(&[]);
    let paths = [0, 1, 2].map(|frame| stage.path().join(format!("screen-{frame}.png")));
    settings.capture_files = (0..).zip(paths.iter().cloned()).collect();

    let result = crate::play_player_windowless(&prepared, &settings);

    assert!(
        paths[0].is_file(),
        "the valid first frame should be captured"
    );
    assert!(
        !paths[1].exists() && !paths[2].exists(),
        "the missing UI placement must not publish the partial frame or any later capture; wrote {:?}",
        paths.each_ref().map(|path| path.is_file())
    );
    let message = result
        .expect_err("the missing placement must end the run")
        .to_string();
    assert!(message.contains("frame 1: frame refused"), "{message}");
    assert!(
        message.contains("missing UI placement for camera"),
        "{message}"
    );
    assert!(message.contains("in host work"), "{message}");
}

#[test]
fn retained_refusal_is_the_same_for_live_and_capture_placement() {
    check_live_and_capture_refusal("portable-camera-canvas-missing-v1", "missing UI placement");
}

#[test]
fn retained_refusal_is_the_same_for_live_and_capture_images() {
    check_live_and_capture_refusal("portable-camera-canvas-image-v1", "missing UI image");
}

#[test]
fn camera_canvas_image_conversion_failure_refuses_live_and_capture() {
    check_live_and_capture_refusal(
        "portable-camera-canvas-conversion-v1",
        "texture conversion failed: TextureFormat 17 textures are not drawn yet",
    );
}

#[test]
fn camera_canvas_missing_gpu_binding_refuses_live_and_capture() {
    check_live_and_capture_refusal("portable-camera-canvas-binding-v1", "_CanvasGrab");
}

fn check_live_and_capture_refusal(kind: &str, reason: &str) {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = fixture(stage.path(), kind);
    let live = {
        let (mut viewer, mut driver, _) =
            start_prepared_fixture(request.clone(), stage.path(), &window(&[]));
        let tick = |frame| RetainedTick {
            frame,
            elapsed: Duration::from_millis(frame * 16),
            dt: Duration::from_millis(16),
        };
        driver.step(&mut viewer, &tick(0)).unwrap();
        driver.step(&mut viewer, &tick(1))
    };
    let prepared = PreparedPlayer {
        config: fixture_config(),
        request,
        data: stage.path().to_owned(),
        screen: None,
        gpu: GpuLaunch::default(),
    };
    let mut settings = window(&[]);
    let first = stage.path().join("accepted.png");
    let refused = stage.path().join("refused.png");
    settings.capture_files = vec![(0, first.clone()), (1, refused.clone())];
    let capture = crate::play_player_windowless(&prepared, &settings).map(drop);
    assert!(first.is_file(), "the first frame was valid");
    assert!(!refused.exists(), "the refused frame must not be captured");
    for outcome in [live, capture] {
        let error = outcome
            .expect_err("both modes must stop at the refused frame")
            .to_string();
        assert!(!error.ends_with(" is not in the frame"), "{error}");
        assert!(error.contains("frame 1: frame refused"), "{error}");
        assert!(
            error.contains(reason) && error.contains("camera"),
            "{error}"
        );
    }
}
