use super::*;
use crate::shader_fixture::{SHADER_FILE, executable_shader, write_objects};
use worldrunner_render_program::unity::synthetic::shaders::{
    ALBEDO, POSITION_AND_UV, TINT, camera_pass_reading,
};
use worldrunner_render_program::unity::synthetic::{PassSpec, shader, shaders};
use worldrunner_scene_viewer::entry_observation::{ColorTarget, PassSlot, Recording, observe};

const BLACK: [u8; 3] = [0, 0, 0];
const MAGENTA: [u8; 3] = [255, 0, 255];

fn fixture(stage: &std::path::Path) -> PathBuf {
    let sample = ALBEDO.replace(
        "position.xy * draw.place.xy + draw.place.zw, position.z",
        "(uv * 2.0 - 1.0) * draw.place.xy + draw.place.zw, 0.0",
    );
    let mut params = shaders::albedo_parameters();
    params.bindings[2].name = "_CanvasGrab".into();
    let sample = shaders::no_cull(shader(
        &[],
        &[PassSpec {
            tags: vec![],
            variants: vec![shaders::variant(&[], &sample, "fs_shifted", params)],
        }],
    ));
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
    std::fs::write(&request, "portable-camera-canvas-v1\n").unwrap();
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
        "host probe confirms B's current grab before the UI request"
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
    let request = fixture(stage.path());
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
        assert!(capture.ticket.is_complete());
        let draws: Vec<_> = trace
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
            .collect();
        let atlas = (
            "offscreen list",
            ColorTarget {
                extent: [SIZE, SIZE * 2],
                levels: 1,
            },
        );
        let screen = (
            "offscreen list",
            ColorTarget {
                extent: [SIZE; 2],
                levels: 1,
            },
        );
        let transparent = |size| {
            (
                "offscreen list",
                ColorTarget {
                    extent: [size; 2],
                    levels: 1,
                },
            )
        };
        let mut expected = vec![
            transparent(8),
            screen,
            atlas,
            screen,
            transparent(12),
            screen,
            atlas,
            screen,
            atlas,
        ];
        if index == 1 {
            expected.drain(..2); // A consumed an empty transparent list and did not produce a grab.
        }
        // Evaluate the recording witness even if the pixel assertion detects the regression.
        eprintln!("composed frame {index} draw order: {draws:?}");
        check_pixels(&captures[index], index == 0);
        assert_eq!(draws, expected);
    }
}
