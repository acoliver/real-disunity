use super::*;
use worldrunner_scene_viewer::entry_observation::{
    ColorTarget, Observation, PassEntry, PassSlot, Recording, observe,
};

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 255, 0];
// Only the intermediate has a mip chain. The grab matches its base extent for an exact copy.
const INTERMEDIATE: ColorTarget = ColorTarget {
    extent: [8, 8],
    levels: 4,
};
const ATLAS: ColorTarget = ColorTarget {
    extent: [SIZE, SIZE],
    levels: 1,
};
const MARKER_ENTRY: PassEntry = PassEntry::nth(PassSlot::GameProgram, 2);
const OPAQUE: PassEntry = PassEntry::new(PassSlot::Opaque);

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
        .map(|r| r.recording.clone())
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum CameraRouteError {
    ExternalMarker,
    MissingMarker,
    RepeatedMarker,
    WrongEntry,
    WrongOrder,
}

fn camera_route(recordings: &[Recording]) -> Result<(), CameraRouteError> {
    if recordings.iter().any(|event| {
        matches!(event, Recording::ExternalOperation { color_targets }
            if color_targets.contains(&INTERMEDIATE))
    }) {
        return Err(CameraRouteError::ExternalMarker);
    }
    let mut marker = recordings
        .iter()
        .enumerate()
        .filter_map(|(index, event)| match event {
            Recording::Draw {
                color_targets,
                entry,
                ..
            } if color_targets.contains(&INTERMEDIATE) => Some((index, *entry)),
            _ => None,
        });
    let (draw, entry) = marker.next().ok_or(CameraRouteError::MissingMarker)?;
    if marker.next().is_some() {
        return Err(CameraRouteError::RepeatedMarker);
    }
    if entry != Some(MARKER_ENTRY) {
        return Err(CameraRouteError::WrongEntry);
    }
    let consumer = recordings
        .iter()
        .position(|event| *event == Recording::Entry(OPAQUE));
    match consumer {
        Some(consumer) if draw < consumer => Ok(()),
        _ => Err(CameraRouteError::WrongOrder),
    }
}

fn assert_camera_route(recordings: &[Recording]) {
    assert_eq!(camera_route(recordings), Ok(()), "{recordings:?}");
}

fn fixture_workload() -> worldrunner_render_post::contracts::RasterId {
    use worldrunner_render_post::contracts::{RasterId, StageId};
    RasterId::new(StageId::new("fixture", 0), 0)
}

fn marker_draw(entry: Option<PassEntry>) -> Recording {
    Recording::Draw {
        workload: fixture_workload(),
        color_targets: vec![INTERMEDIATE],
        entry,
    }
}

fn external_marker() -> Recording {
    Recording::ExternalOperation {
        color_targets: vec![INTERMEDIATE],
    }
}

#[test]
fn camera_route_rejects_fallback_only() {
    let events = [external_marker(), Recording::Entry(OPAQUE)];
    assert_eq!(camera_route(&events), Err(CameraRouteError::ExternalMarker));
}

#[test]
fn camera_route_rejects_double_record_at_different_authored_entries() {
    let duplicate = PassEntry::nth(PassSlot::GameProgram, MARKER_ENTRY.occurrence() + 1);
    let events = [
        Recording::Entry(MARKER_ENTRY),
        marker_draw(Some(MARKER_ENTRY)),
        Recording::Entry(duplicate),
        marker_draw(Some(duplicate)),
        Recording::Entry(OPAQUE),
    ];
    assert_eq!(camera_route(&events), Err(CameraRouteError::RepeatedMarker));
}

#[test]
fn camera_route_rejects_double_record_across_authored_and_external_routes() {
    let events = [
        Recording::Entry(MARKER_ENTRY),
        marker_draw(Some(MARKER_ENTRY)),
        external_marker(),
        marker_draw(None),
        Recording::Entry(OPAQUE),
    ];
    assert_eq!(camera_route(&events), Err(CameraRouteError::ExternalMarker));
}

#[test]
fn camera_route_rejects_the_wrong_authored_occurrence() {
    let other = PassEntry::nth(PassSlot::GameProgram, MARKER_ENTRY.occurrence() + 1);
    let events = [
        Recording::Entry(other),
        marker_draw(Some(other)),
        Recording::Entry(OPAQUE),
    ];
    assert_eq!(camera_route(&events), Err(CameraRouteError::WrongEntry));
}

#[test]
fn camera_route_requires_the_marker_before_opaque_zero() {
    let events = [
        Recording::Entry(OPAQUE),
        Recording::Entry(MARKER_ENTRY),
        marker_draw(Some(MARKER_ENTRY)),
        Recording::Entry(PassEntry::nth(PassSlot::Opaque, 1)),
    ];
    assert_eq!(camera_route(&events), Err(CameraRouteError::WrongOrder));
    assert_eq!(
        camera_route(&events[1..]),
        Err(CameraRouteError::WrongOrder)
    );
}

#[test]
fn camera_route_accepts_unrelated_external_work() {
    let color_targets = vec![ColorTarget {
        extent: INTERMEDIATE.extent,
        levels: 1,
    }];
    let events = [
        Recording::ExternalOperation {
            color_targets: color_targets.clone(),
        },
        Recording::Draw {
            workload: fixture_workload(),
            color_targets,
            entry: None,
        },
        Recording::Entry(MARKER_ENTRY),
        marker_draw(Some(MARKER_ENTRY)),
        Recording::Entry(OPAQUE),
    ];
    assert_camera_route(&events);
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
    let active = recordings(&trace, 0);
    let idle = recordings(&trace, 1);
    assert_stock_draws(
        &active,
        &[
            (MARKER_ENTRY, INTERMEDIATE),
            (PassEntry::nth(PassSlot::GameProgram, 4), ATLAS),
        ],
    );
    assert_stock_draws(&idle, &[(PassEntry::nth(PassSlot::GameProgram, 2), ATLAS)]);
    assert_camera_route(&active);
}

fn assert_stock_draws(recordings: &[Recording], expected: &[(PassEntry, ColorTarget)]) {
    let draws: Vec<_> = recordings
        .iter()
        .filter_map(|event| match event {
            Recording::Draw {
                entry,
                color_targets,
                ..
            } => Some((*entry, color_targets.as_slice())),
            _ => None,
        })
        .collect();
    let expected: Vec<_> = expected
        .iter()
        .map(|(entry, target)| (Some(*entry), std::slice::from_ref(target)))
        .collect();
    assert_eq!(draws, expected, "{recordings:?}");
}

#[test]
fn authored_resize_reuses_the_flushed_writer_on_the_new_screen_and_idle() {
    use crate::gpu_player::authored_flush_tests::marker_resources;
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = marker_resources(stage.path(), "resize");
    let (viewer, mut driver, (gpu, authority)) =
        start_prepared_fixture(request, stage.path(), &window(&[0, 1, 2, 3]));
    let trace = observe(|| {
        let mut run = viewer.windowless(&mut driver, Some(gpu)).unwrap();
        let deadline = Instant::now() + Duration::from_mins(1);
        for (frame, submissions) in [2, 1, 2, 1].into_iter().enumerate() {
            let before = authority.submitted_serial();
            while !run.frame().unwrap() {
                run.poll().unwrap();
                assert!(Instant::now() < deadline, "frame {frame} did not submit");
            }
            assert_eq!(authority.submitted_serial(), before + submissions);
            while !authority.settled_through(before + submissions) {
                run.poll().unwrap();
                assert!(Instant::now() < deadline, "frame {frame} did not settle");
            }
            if frame == 0 {
                run.resize([SIZE * 2, SIZE]).unwrap();
            }
        }
        run.shutdown().unwrap();
    });
    let captures = driver.script.finish().unwrap();
    let center = |frame| {
        let image = capture_of(&captures, frame);
        image.rgb(image.width / 2, image.height / 2)
    };
    assert_eq!(center(0), RED);
    assert_ne!(
        center(1),
        RED,
        "resize cannot inherit the retired screen's readiness"
    );
    assert_eq!(capture_of(&captures, 2).width, SIZE * 2);
    assert_eq!(center(2), BLUE);
    assert_eq!(center(3), BLUE);
    let draws: Vec<_> = trace
        .recordings
        .iter()
        .filter(|r| {
            matches!(r.recording,
        Recording::Draw { workload, .. } if workload.stage.name == "offscreen list")
        })
        .collect();
    assert_eq!(draws.len(), 2);
    assert!(!draws[0].frame.same_transaction(&draws[1].frame));
    for draw in draws {
        assert!(
            matches!(draw.recording, Recording::Draw { entry: Some(entry), .. } if entry.slot() == PassSlot::GameProgram)
        );
        assert_eq!(
            draw.frame.status(),
            worldrunner_render_gpu::submission::TransactionStatus::Submitted
        );
        assert!(
            trace
                .captures
                .iter()
                .all(|capture| capture.ticket.is_complete()
                    && !capture.frame.same_transaction(&draw.frame))
        );
    }
}
