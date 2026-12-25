use super::*;
use crate::offscreen::tests::kernels::{
    code,
    compute_bytes::{Binding, Kernel, Variant},
    shader_bytes, write_compute,
};
use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};
use crate::shader_fixture::{SHADER_FILE, executable_shader, write_objects};
use worldrunner_render_gpu::submission::TransactionStatus;
use worldrunner_render_program::unity::synthetic::{
    PassSpec, SyntheticShader, shader,
    shaders::{TINT, no_cull, tint_parameters, variant},
};
use worldrunner_scene_viewer::entry_observation::{PassSlot, Record, Recording, WorkKind, observe};

fn fixture(directory: &Path) -> std::path::PathBuf {
    write_copy_kernel(directory);
    marker_resources(directory, "flush")
}

/// Writes `flush.assets`, whose kernel `Copy` compares its input texture with the marker and
/// writes the result into a buffer and a storage image.
pub(crate) fn write_copy_kernel(directory: &Path) {
    let mut variant_code = Variant::new(
        &code(
            r"
@group(0) @binding(0) var input: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<u32>;
@group(0) @binding(2) var image: texture_storage_2d<rgba8unorm, write>;
@compute @workgroup_size(2, 2) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let marker = textureLoad(input, vec2<i32>(id.xy), 0);
    // The draws overlap in column 1. Column 3 retains the clear.
    let red = vec4<f32>(1., 0., 0., 1.);
    let green = vec4<f32>(0., 1., 0., 1.);
    let magenta = vec4<f32>(1., 0., 1., 1.);
    let expected = select(select(green, magenta, id.x == 3u), red, id.x == 0u);
    let exact = all(marker == expected);
    output[id.y * 4u + id.x] = select(0u, 37u, exact);
    textureStore(image, vec2<i32>(id.xy), vec4<f32>(0., f32(exact), 0., 1.));
}",
        ),
        [2, 2, 1],
    );
    variant_code.textures = vec![Binding::texture("_Heights", 0, None, 2)];
    variant_code.writable = vec![
        Binding::writable("_Output", 1),
        Binding::image("_Image", 2, 2),
    ];
    write_compute(
        directory,
        "flush.assets",
        vec![(
            1,
            shader_bytes("Transform", vec![Kernel::single("Copy", variant_code)]),
        )],
    );
}

pub(crate) fn marker_resources(directory: &Path, fixture: &str) -> std::path::PathBuf {
    let marker = no_cull(shader(
        &[],
        &[PassSpec {
            tags: vec![("LIGHTMODE", "Alpha")],
            variants: vec![variant(&[], TINT, "fs_main", tint_parameters())],
        }],
    ));
    material_resources(directory, fixture, &marker)
}

/// Writes the material `fixture/camera-marker` with `marker` as its shader, and the request that
/// runs `portable-authored-{fixture}-v1`.
pub(crate) fn material_resources(
    directory: &Path,
    fixture: &str,
    marker: &SyntheticShader,
) -> std::path::PathBuf {
    write_objects(directory, SHADER_FILE, vec![executable_shader(1, marker)]);
    let passes = marker.shader.parsed.sub_shaders[0].passes.len();
    let resources = serde_json::json!({
        "entries": [{"path": "fixture/camera-marker", "class": "Material", "asset": 1}],
        "assets": [
            {"type": "Shader", "name": "fixture/marker-shader", "render_queue": 2000,
             "pass_count": passes, "pass_names": vec![""; passes], "subshader_count": 1,
             "tags": [], "fallback": "", "file": SHADER_FILE, "path_id": 1},
            {"type": "Material", "name": "fixture/marker", "shader": 0,
             "render_queue": 2000, "keywords": [], "tags": [], "disabled_passes": [],
             "floats": [], "ints": [], "colors": [], "textures": []}
        ]
    });
    std::fs::write(directory.join("resources.json"), resources.to_string()).unwrap();
    let request = directory.join(format!("authored-{fixture}.fixture"));
    std::fs::write(&request, format!("portable-authored-{fixture}-v1\n")).unwrap();
    request
}

fn assert_route(records: &[Record], split: bool) {
    let draws: Vec<_> = records
        .iter()
        .filter(|record| matches!(record.recording, Recording::Draw { .. }))
        .collect();
    assert_eq!(draws.len(), 3, "two draws of A, one draw of B");
    let kinds = |recording: &Recording| match recording {
        Recording::Work { kind, .. } => Some(*kind),
        _ => None,
    };
    let typed: Vec<_> = records
        .iter()
        .filter(|record| kinds(&record.recording).is_some())
        .collect();
    let dispatches: Vec<_> = typed
        .iter()
        .filter(|record| kinds(&record.recording).unwrap() == WorkKind::Dispatch)
        .collect();
    let texture_reads = typed
        .iter()
        .filter(|record| kinds(&record.recording).unwrap() == WorkKind::TextureReadback)
        .count();
    let buffer_reads = typed
        .iter()
        .filter(|record| kinds(&record.recording).unwrap() == WorkKind::BufferReadback)
        .count();
    assert!(
        dispatches.len() == 1 && texture_reads >= 2 && buffer_reads == 1,
        "typed placed dispatch/readback missing: {} dispatches, {texture_reads} texture copies (including probes), {buffer_reads} buffer copies",
        dispatches.len()
    );
    let dispatch = dispatches[0];
    assert_eq!(draws[0].frame.same_transaction(&dispatch.frame), !split);
    assert!(draws[1].frame.same_transaction(&dispatch.frame));
    assert_read_order(records, &draws, &typed, dispatch, &kinds);
    assert_submitted_game_entries(draws.into_iter().chain(typed));
}

fn assert_read_order(
    records: &[Record],
    draws: &[&Record],
    typed: &[&Record],
    dispatch: &Record,
    kinds: &impl Fn(&Recording) -> Option<WorkKind>,
) {
    let reads: Vec<_> = typed
        .iter()
        .filter(|record| {
            kinds(&record.recording).unwrap() == WorkKind::TextureReadback
                && !record.frame.same_transaction(&dispatch.frame)
        })
        .collect();
    assert_eq!(
        reads.len(),
        2,
        "two placed pixel reads apart from dispatch probes"
    );
    assert!(!reads[0].frame.same_transaction(&draws[2].frame));
    assert!(reads[1].frame.same_transaction(&draws[2].frame));
    let buffers: Vec<_> = typed
        .iter()
        .filter(|record| kinds(&record.recording).unwrap() == WorkKind::BufferReadback)
        .collect();
    assert_eq!(buffers.len(), 1);
    assert!(!buffers[0].frame.same_transaction(&reads[1].frame));
    let position = |record: &Record| {
        records
            .iter()
            .position(|r| std::ptr::eq(r, record))
            .unwrap()
    };
    let order = [
        draws[0], draws[1], dispatch, reads[0], draws[2], reads[1], buffers[0],
    ]
    .map(position);
    assert!(order.is_sorted());
}

fn assert_submitted_game_entries<'a>(records: impl Iterator<Item = &'a Record>) {
    for record in records {
        let (Recording::Draw { entry, .. } | Recording::Work { entry, .. }) = record.recording
        else {
            unreachable!();
        };
        assert!(entry.is_some_and(|entry| entry.slot() == PassSlot::GameProgram));
        assert_eq!(record.frame.status(), TransactionStatus::Submitted);
    }
}

#[test]
fn player_flush_reads_authored_camera_and_dispatch_in_call_order() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = fixture(stage.path());
    for (budget, planned) in [(usize::MAX, 2), (1, 1)] {
        let gpu = PlayerGpu::headless(stage.path(), &GpuLaunch::default()).unwrap();
        gpu.host().set_draw_budget(budget);
        let mut host = booted_fixture_host();
        gpu.install(&mut host, false).unwrap();
        let trace = observe(|| host.run_slice(&request).unwrap());
        let report = gpu.report();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.flushes, 1);
        assert_eq!(report.buffers_written, 1);
        assert_eq!(report.pixel_reads, 2);
        assert_eq!(report.pixel_reads_refused["integer format"], 1);
        assert_eq!(report.failures["dispatch:Unreadable"], 1);
        assert_eq!(report.planner.draws_held_most, planned);
        assert_route(&trace.recordings, budget == 1);
    }
}

#[test]
fn authored_headless_draw_and_tap_share_one_submission() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = marker_resources(stage.path(), "headless");
    let gpu = PlayerGpu::headless(stage.path(), &GpuLaunch::default()).unwrap();
    gpu.set_screen(Some([8, 4]));
    let file = stage.path().join("tap.png");
    gpu.set_reads(vec![crate::TargetRead {
        frame: 0,
        record: 2,
        file: file.clone(),
    }]);
    let mut host = booted_fixture_host();
    gpu.install(&mut host, false).unwrap();
    host.run_slice(&request).unwrap();
    host.advance(16_000_000, 1_000_000_000).unwrap();
    let before = gpu.authority.submitted_serial();
    let trace = observe(|| gpu.frame(&mut host).unwrap());
    assert_eq!(
        gpu.authority.submitted_serial(),
        before + 1,
        "{:?}",
        gpu.report()
    );
    {
        let report = gpu.report();
        assert_eq!(report.dispatches, 1, "snapshot dispatch was counted");
        assert!(!report.notes.contains_key("dispatches ran"));
        assert_eq!(report.pixel_reads, 0);
        assert!(report.pixel_reads_refused.is_empty());
        assert_eq!(report.reads_unwritten, 0);
    }
    assert_eq!(gpu.drawn_screen(), Some(0));
    let native: Vec<_> = trace
        .recordings
        .iter()
        .filter(|r| matches!(r.recording, Recording::Draw { .. } | Recording::Work { .. }))
        .collect();
    assert!(
        matches!(&native[..], [draw, tap]
        if matches!(draw.recording, Recording::Draw { entry: Some(entry), .. } if entry.slot() == PassSlot::GameProgram)
            && matches!(tap.recording, Recording::Work { kind: WorkKind::TextureReadback, entry: Some(entry), .. } if entry.slot() == PassSlot::GameProgram)
            && draw.frame.same_transaction(&tap.frame)
            && tap.frame.status() == TransactionStatus::Submitted),
        "{native:?}"
    );
    let (size, bytes) = crate::retained_driver::screen_run_tests::decoded(&file);
    assert_eq!(size, [8, 4]);
    assert_eq!(bytes, [0, 0, 255, 255].repeat(32));
    assert_eq!(gpu.host().read_screen(0).unwrap().rgba, bytes);
    let before_idle = gpu.authority.submitted_serial();
    let idle = observe(|| gpu.frame(&mut host).unwrap());
    assert!(idle.recordings.is_empty());
    assert_eq!(gpu.authority.submitted_serial(), before_idle);
}

#[test]
fn authored_headless_refusal_leaves_the_target_read_unwritten() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = marker_resources(stage.path(), "headless");
    let gpu = PlayerGpu::headless(stage.path(), &GpuLaunch::default()).unwrap();
    gpu.set_screen(Some([8, 4]));
    gpu.host().set_constants_limit(8);
    let file = stage.path().join("refused.png");
    gpu.set_reads(vec![crate::TargetRead {
        frame: 0,
        record: 2,
        file: file.clone(),
    }]);
    let mut host = booted_fixture_host();
    gpu.install(&mut host, false).unwrap();
    host.run_slice(&request).unwrap();
    host.advance(16_000_000, 1_000_000_000).unwrap();
    let before = gpu.authority.submitted_serial();
    let trace = observe(|| gpu.frame(&mut host).unwrap());
    let refusal = gpu.take_refusal().expect("frame refusal");
    assert!(refusal.contains("constants"), "{refusal}");
    assert!(gpu.take_refusal().is_none());
    let report = gpu.report();
    assert_eq!(report.refused_works, 1);
    assert_eq!(report.reads_unwritten, 1);
    assert!(
        report
            .errors
            .keys()
            .any(|error| error.contains("constants"))
    );
    assert!(trace.recordings.is_empty());
    assert_eq!(gpu.authority.submitted_serial(), before);
    assert_eq!(gpu.drawn_screen(), None);
    assert!(!file.exists());
}

/// Runs the authored flush fixture once on a player whose drain is `drain`, returning the player
/// and the result of the slice.
fn flush_with(
    stage: &Path,
    drain: Option<worldrunner_scene_viewer::RenderDrain>,
) -> (PlayerGpu, Result<(), String>) {
    let request = fixture(stage);
    let gpu = PlayerGpu::headless(stage, &GpuLaunch::default()).unwrap();
    if let Some(drain) = drain {
        gpu.set_render_drain(drain);
    }
    let mut host = booted_fixture_host();
    gpu.install(&mut host, false).unwrap();
    let outcome = host
        .run_slice(&request)
        .map(drop)
        .map_err(|e| e.to_string());
    (gpu, outcome)
}

#[test]
fn flush_drains_the_render_thread_before_executing() {
    use std::sync::{Arc, Mutex};
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = fixture(stage.path());
    let gpu = PlayerGpu::headless(stage.path(), &GpuLaunch::default()).unwrap();
    // The submission serial the drain sees: execute has not submitted anything yet.
    let authority = gpu.authority.clone();
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&log);
    gpu.set_render_drain(worldrunner_scene_viewer::RenderDrain::new(move || {
        seen.lock().unwrap().push(authority.submitted_serial());
        Ok(())
    }));
    let before = gpu.authority.submitted_serial();
    let mut host = booted_fixture_host();
    gpu.install(&mut host, false).unwrap();
    host.run_slice(&request).unwrap();
    assert_eq!(
        *log.lock().unwrap(),
        [before],
        "one drain, before any submission"
    );
    assert!(
        gpu.authority.submitted_serial() > before,
        "the flush executed after the drain"
    );
    let report = gpu.report();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.flushes, 1);
    assert_eq!(report.buffers_written, 1);
}

#[test]
fn flush_with_no_render_thread_executes_without_waiting() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let (gpu, outcome) = flush_with(stage.path(), None);
    outcome.unwrap();
    let report = gpu.report();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.flushes, 1);
    assert_eq!(report.buffers_written, 1);
    assert_eq!(report.pixel_reads, 2);
}

#[test]
fn a_drain_error_fails_the_flush_and_skips_execute() {
    use worldrunner_scene_viewer::{RenderDrain, ViewerError};
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let drain = RenderDrain::new(|| Err(ViewerError::Driver("render thread ended".into())));
    let (gpu, _outcome) = flush_with(stage.path(), Some(drain));
    let report = gpu.report();
    let (message, count) = report
        .errors
        .iter()
        .next()
        .expect("the drain error is counted");
    assert!(message.contains("render thread ended"), "{message}");
    assert_eq!(*count, 1);
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    assert_eq!(report.buffers_written, 0, "execute did not run");
    assert_eq!(report.pixel_reads, 0, "execute did not run");
    assert_eq!(gpu.authority.submitted_serial(), 0, "nothing was submitted");
}

#[test]
fn no_flush_is_built_on_the_calling_thread() {
    let _turn = fixture_turn();
    let stage = tempfile::tempdir().unwrap();
    let request = fixture(stage.path());
    let gpu = PlayerGpu::headless(stage.path(), &GpuLaunch::default()).unwrap();
    let mut host = booted_fixture_host();
    gpu.install(&mut host, false).unwrap();
    host.run_slice(&request).unwrap();
    let report = gpu.report();
    assert_eq!(report.flushes, 1);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let built = gpu.host().built_on;
    assert!(built.is_some(), "the flush was built");
    assert_ne!(built, Some(std::thread::current().id()));
}
