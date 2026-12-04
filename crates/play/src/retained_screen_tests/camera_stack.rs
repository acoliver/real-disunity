use super::*;
use worldrunner_scene_viewer::entry_observation::{Observation, PassSlot, Recording, observe};

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 255, 0];

fn camera_fixture(stock: bool) -> (tempfile::TempDir, PathBuf) {
    use crate::shader_fixture::{SHADER_FILE, executable_shader, write_objects};
    use worldrunner_render_program::unity::synthetic::shaders::{
        POSITION_AND_UV, TINT, camera_pass_reading, camera_passes,
    };
    const MARKER: i64 = 7103;
    const OVERLAY: i64 = 7104;
    let overlay = TINT.replace(
        "position.xy * draw.place.xy",
        "(uv * 2.0 - 1.0) * draw.place.xy",
    );
    let overlay = camera_pass_reading(&overlay, &POSITION_AND_UV);
    let stage = tempfile::tempdir().unwrap();
    let file = if stock {
        "retained-camera-stock.fixture"
    } else {
        "retained-camera-stack.fixture"
    };
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../csharp/PortableFixture")
        .join(file);
    let request = stage.path().join(file);
    std::fs::copy(source, &request).unwrap();
    write_objects(
        stage.path(),
        SHADER_FILE,
        vec![
            executable_shader(MARKER, &camera_passes()),
            executable_shader(OVERLAY, &overlay),
        ],
    );
    let resources = serde_json::json!({
        "entries": [
            {"path": "fixture/camera-marker", "class": "Material", "asset": 1},
            {"path": "fixture/camera-overlay", "class": "Material", "asset": 3}
        ],
        "assets": [
            {"type": "Shader", "name": "fixture/camera-marker-shader", "render_queue": 2000,
             "pass_count": 2, "pass_names": ["", ""], "subshader_count": 1,
             "tags": [], "fallback": "", "file": SHADER_FILE, "path_id": MARKER},
            {"type": "Material", "name": "fixture/camera-marker", "shader": 0,
             "render_queue": 2000, "keywords": [], "tags": [], "disabled_passes": [],
             "floats": [], "ints": [], "colors": [], "textures": []},
            {"type": "Shader", "name": "fixture/camera-overlay-shader", "render_queue": 3000,
             "pass_count": 1, "pass_names": [""], "subshader_count": 1,
             "tags": [], "fallback": "", "file": SHADER_FILE, "path_id": OVERLAY},
            {"type": "Material", "name": "fixture/camera-overlay", "shader": 2,
             "render_queue": 3000, "keywords": [], "tags": [], "disabled_passes": [],
             "floats": [], "ints": [], "colors": [], "textures": []}
        ]
    });
    std::fs::write(stage.path().join("resources.json"), resources.to_string()).unwrap();
    (stage, request)
}

fn recordings(observation: &Observation, index: usize) -> Vec<Recording> {
    let capture = &observation.captures[index];
    assert!(capture.ticket.is_complete());
    observation
        .recordings
        .iter()
        .filter(|r| r.frame.same_transaction(&capture.frame))
        .map(|r| r.recording)
        .collect()
}

fn assert_camera_route(recordings: &[Recording]) {
    let opaque = recordings
        .iter()
        .position(|event| {
            matches!(event,
        Recording::Entry(entry) if entry.slot() == PassSlot::Opaque)
        })
        .unwrap();
    let native: Vec<_> = recordings
        .iter()
        .enumerate()
        .filter_map(|(index, event)| match event {
            Recording::Draw { workload, entry }
                if workload.stage.name == "offscreen list" && workload.occurrence == 1 =>
            {
                Some((index, *workload, *entry))
            }
            _ => None,
        })
        .collect();
    let authored = native
        .iter()
        .filter(|(index, _, entry)| {
            *index < opaque && entry.is_some_and(|entry| matches!(entry.slot(), PassSlot::Game(_)))
        })
        .count();
    let external = recordings
        .iter()
        .filter(|event| {
            matches!(event,
        Recording::ExternalOperation(id) if id.stage.name == "offscreen list" && id.occurrence == 1)
        })
        .count();
    assert_eq!(
        (authored, external, native.len()),
        (1, 0, 1),
        "(authored camera draws before opaque, external roster, total live camera draws): {recordings:?}"
    );
}

fn draw_count(recordings: &[Recording]) -> usize {
    recordings
        .iter()
        .filter(|event| matches!(event, Recording::Draw { .. }))
        .count()
}

fn assert_pixels(capture: &Capture, marker: [u8; 3]) {
    assert_eq!(
        capture.rgb(capture.width / 2, capture.height / 2),
        marker,
        "frame {}",
        capture.frame
    );
    assert_eq!(
        capture.rgb(capture.width / 2 - 16, capture.height / 2 - 8),
        GREEN,
        "overlay in frame {}",
        capture.frame
    );
}

fn run_stack(resize: bool) -> (Vec<Capture>, Observation) {
    let (stage, request) = camera_fixture(false);
    let mut settings = window(&[0, 1, 2, 3, 4]);
    settings.max_frames = Some(5);
    let data = stage.path().join("player-data");
    std::fs::create_dir(&data).unwrap();
    std::fs::rename(stage.path().join("Resources"), data.join("Resources")).unwrap();
    let (viewer, mut driver, (gpu, authority)) = start_prepared_fixture(request, &data, &settings);
    driver.terminal_frame = Some(4);
    let observation = observe(|| {
        let mut run = viewer.windowless(&mut driver, Some(gpu)).unwrap();
        let deadline = Instant::now() + Duration::from_mins(1);
        for frame in 0..5 {
            let before = authority.submitted_serial();
            while !run.frame().unwrap() {
                assert!(Instant::now() < deadline, "frame {frame} was not submitted");
                std::thread::yield_now();
            }
            let serial = before + 1;
            assert_eq!(
                authority.submitted_serial(),
                serial,
                "one enqueue for frame {frame}"
            );
            while !authority.settled_through(serial) {
                run.poll().unwrap();
                assert!(Instant::now() < deadline, "frame {frame} did not complete");
                std::thread::yield_now();
            }
            if !run.is_closed() {
                run.poll().unwrap();
            }
            if resize && frame == 0 {
                run.resize([SIZE * 2, SIZE]).unwrap();
            }
        }
        run.shutdown().unwrap();
    });
    let captures = driver.script.finish().unwrap();
    let terminal = driver
        .script
        .take_terminal_captures()
        .pop()
        .unwrap()
        .terminal;
    assert_eq!(terminal.frame, 4);
    assert_eq!(observation.captures.len(), captures.len());
    assert!(
        observation.captures[4]
            .ticket
            .same_callback_owner(&terminal.ticket)
    );
    for (i, capture) in observation.captures.iter().enumerate() {
        assert!(capture.frame.authority().same_authority(&authority));
        assert!(authority.settled_through(capture.serial));
        if i > 0 {
            assert_eq!(capture.serial, observation.captures[i - 1].serial + 1);
        }
    }
    (captures, observation)
}

#[test]
fn retained_camera_stack_records_authored_entry_once_in_the_composed_submission() {
    let _turn = fixture_turn();
    let (captures, trace) = run_stack(false);
    for (frame, marker) in [(0, RED), (1, BLUE)] {
        assert_pixels(capture_of(&captures, frame), marker);
    }
    for index in [0, 1] {
        let events = recordings(&trace, index);
        assert_eq!(
            draw_count(&events),
            3,
            "marker, screen sample and atlas: {events:?}"
        );
        assert_camera_route(&events);
    }
}

#[test]
fn retained_camera_stack_distinguishes_same_frame_and_prior_frame_reads_and_idle_screen() {
    let _turn = fixture_turn();
    let (captures, trace) = run_stack(false);
    for (frame, marker) in [(0, RED), (1, BLUE), (2, BLUE), (3, BLUE), (4, YELLOW)] {
        assert_pixels(capture_of(&captures, frame), marker);
    }
    assert_eq!(
        draw_count(&recordings(&trace, 2)),
        2,
        "prior frame sample and atlas"
    );
    assert_eq!(
        draw_count(&recordings(&trace, 3)),
        1,
        "only atlas while idle"
    );
    assert_camera_route(&recordings(&trace, 1));
}

#[test]
fn retained_camera_stack_replaces_the_screen_after_resize() {
    let _turn = fixture_turn();
    let (captures, trace) = run_stack(true);
    let first = capture_of(&captures, 0);
    let replacement = capture_of(&captures, 1);
    assert_eq!((first.width, replacement.width), (SIZE, SIZE * 2));
    assert_pixels(first, RED);
    assert_pixels(replacement, BLUE);
    assert_camera_route(&recordings(&trace, 1));
}

#[test]
fn retained_camera_stack_records_offscreen_work_alongside_stock_scene() {
    let _turn = fixture_turn();
    let (stage, request) = camera_fixture(true);
    let (viewer, mut driver, gpu) = start_prepared_fixture(request, stage.path(), &window(&[0, 3]));
    let trace = observe(|| {
        run_frames(viewer, &mut driver, gpu);
    });
    assert!(driver.gpu.drawn_screen().is_none());
    let captures = driver.script.finish().unwrap();
    let first = capture_of(&captures, 0);
    let idle = capture_of(&captures, 3);
    assert_eq!(first.rgb(16, 24), GREEN);
    assert_eq!(
        first.pixels, idle.pixels,
        "stock and overlay survive offscreen draw"
    );
    assert_eq!(
        draw_count(&recordings(&trace, 1)),
        1,
        "only atlas while idle"
    );
    assert_camera_route(&recordings(&trace, 0));
}
