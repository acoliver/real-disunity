//! Repeated builds must do less work while emitting the same uploads and pixels as cold builds.

use std::time::{Duration, Instant};

use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::contracts::{RasterId, TypedWork};
use worldrunner_render_program::ids::{CameraId, MaterialId, MeshId, RendererId, TextureId};
use worldrunner_render_program::layers::TextureInput;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_render_program::runtime::RuntimeStats;
use worldrunner_render_program::unity::offscreen::BuildMetrics;
use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Record};
use worldrunner_render_program::unity::shader::{PassSelector, ProgramShader};
use worldrunner_render_program::unity::synthetic::shaders::camera_passes;

use super::camera::{CAMERA, LEFT, SHADER, TARGET, halves};
use super::rig::{Rig, quad, source, texture};
use crate::common::{Gpu, named};

const OTHER: TextureId = TextureId(11);
const ALBEDO: TextureId = TextureId(12);
const TINT: [f32; 4] = [0.75, 0.5, 0.25, 1.0];

fn noop() -> Rig {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    Rig::on(Gpu {
        device,
        authority: SubmissionAuthority::new(queue),
    })
}

fn two_passes(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = halves(rig, 1 << LEFT);
    let other = CameraId(2);
    let mut gamma = frame.cameras[&CAMERA].clone();
    gamma.culling_mask = 1 << 2;
    gamma.pass = PassSelector::Index(1);
    frame.cameras.insert(other, gamma);
    frame.render_textures.push(texture(OTHER.0, [8, 8]));
    frame.records.push(Record::CameraRender {
        camera: other,
        target: OTHER,
    });
    for id in [1, 2] {
        frame
            .materials
            .get_mut(&MaterialId(id))
            .unwrap()
            .properties
            .values
            .set("_Tint", PropertyValue::Vector(TINT));
    }
    frame
        .materials
        .get_mut(&MaterialId(2))
        .unwrap()
        .properties
        .textures
        .insert(
            "_Albedo".to_owned(),
            TextureInput {
                texture: ALBEDO,
                sampler: None,
            },
        );
    put_albedo(rig, 255);
    frame
}

fn put_albedo(rig: &mut Rig, red: u8) {
    rig.state
        .set_texture(
            &mut rig.runtime,
            &source(ALBEDO.0, [1, 1], vec![red, 255, 255, 255]),
        )
        .unwrap();
}

fn change_one_float(frame: &mut OffscreenFrame) {
    let mut tint = TINT;
    tint[0] = 0.125;
    frame
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .properties
        .values
        .set("_Tint", PropertyValue::Vector(tint));
}

fn uploads(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<Vec<u8>> {
    let operations = rig.build(frame).unwrap();
    assert_eq!(operations.planned_draws(), 2);
    operations
        .operations()
        .iter()
        .filter_map(|op| match &op.work {
            TypedWork::Upload { bytes, .. } => Some(bytes.clone()),
            _ => None,
        })
        .collect()
}

fn cold_uploads(frame: &OffscreenFrame, red: u8) -> Vec<Vec<u8>> {
    let mut cold = noop();
    two_passes(&mut cold);
    if red != 255 {
        put_albedo(&mut cold, red);
    }
    uploads(&mut cold, frame)
}

fn work(before: RuntimeStats, after: RuntimeStats) -> [u64; 4] {
    [
        after.blocks_packed - before.blocks_packed,
        after.blocks_reused - before.blocks_reused,
        after.plans_selected - before.plans_selected,
        after.plans_reused - before.plans_reused,
    ]
}

fn described(before: RuntimeStats, after: RuntimeStats) -> [u64; 3] {
    [
        after.geometry_described - before.geometry_described,
        after.attachments_described - before.attachments_described,
        after.reads_described - before.reads_described,
    ]
}

#[test]
fn frame_two_registers_cold_views_and_uses_without_describing_them_again() {
    let mut rig = noop();
    let frame = two_passes(&mut rig);
    let cold = registered_uses(&mut rig, &frame);
    let before = rig.runtime.stats();
    assert!(cold.0 > 0 && cold.1 > 0);
    assert_eq!(described(RuntimeStats::default(), before), [2, 2, 2]);
    assert_eq!(registered_uses(&mut rig, &frame), cold);
    assert_eq!(described(before, rig.runtime.stats()), [0, 0, 0]);
}

fn registered_uses(rig: &mut Rig, frame: &OffscreenFrame) -> (u64, usize) {
    let before = rig.runtime.stats().tracker_views_registered;
    let operations = rig.build(frame).unwrap();
    let uses = operations
        .operations()
        .iter()
        .map(|op| {
            let raster = match &op.work {
                TypedWork::Draws { pass, .. } => {
                    pass.uses.len()
                        + pass.colors.iter().flatten().count()
                        + usize::from(pass.depth.is_some())
                }
                _ => 0,
            };
            op.textures.len() + op.buffers.len() + raster
        })
        .sum();
    (rig.runtime.stats().tracker_views_registered - before, uses)
}

#[test]
fn measured_build_records_all_phases_inside_the_build_and_counts_prototype_reuse() {
    let mut rig = noop();
    let frame = two_passes(&mut rig);
    let cold = measured_build(&mut rig, &frame);
    assert_eq!(cold.camera_passes.get(), 2);
    assert_eq!(cold.planned_draws.get(), 2);
    assert_eq!(cold.uniform_blocks_packed.get(), 4);
    assert!(cold.bytes_packed.get() > 0);
    assert!(cold.descriptions_rebuilt.get() > 0);
    assert_eq!(cold.pipeline_prototype_hits.get(), 0);
    assert_eq!(cold.pipeline_prototype_misses.get(), 2);

    let warm = measured_build(&mut rig, &frame);
    assert_eq!(warm.descriptions_rebuilt.get(), 0);
    assert!(warm.descriptions_reused.get() > 0);
    assert_eq!(warm.uniform_blocks_packed.get(), 0);
    assert_eq!(warm.bytes_packed.get(), 0);
    assert_eq!(warm.pipeline_prototype_hits.get(), 0);
    assert_eq!(warm.pipeline_prototype_misses.get(), 0);

    // Replacing the texture invalidates its checked bind group and draw, not their pipeline.
    put_albedo(&mut rig, 64);
    let rebound = measured_build(&mut rig, &frame);
    assert_eq!(rebound.pipeline_prototype_hits.get(), 1);
    assert_eq!(rebound.pipeline_prototype_misses.get(), 0);
}

fn measured_build(rig: &mut Rig, frame: &OffscreenFrame) -> BuildMetrics {
    let metrics = BuildMetrics::default();
    let started = Instant::now();
    let operations = rig
        .state
        .build_measured(&mut rig.runtime, &rig.arena, frame, Some(&metrics))
        .unwrap();
    let build = started.elapsed();
    for (name, elapsed) in [
        ("targets", metrics.targets.get()),
        ("plan", metrics.plan.get()),
        ("pack_constants", metrics.pack_constants.get()),
        ("upload", metrics.upload.get()),
        ("finish", metrics.finish.get()),
    ] {
        assert!(elapsed > Duration::ZERO, "no time recorded for {name}");
    }
    let packing = metrics.pack_constants.get();
    let exclusive_plan = metrics.plan.get().checked_sub(packing).unwrap();
    assert!(
        metrics.targets.get()
            + exclusive_plan
            + packing
            + metrics.upload.get()
            + metrics.finish.get()
            <= build
    );
    assert_eq!(operations.planned_draws(), 2);
    metrics
}

#[test]
fn unchanged_two_pass_build_reuses_every_block_and_selection() {
    let mut rig = noop();
    let frame = two_passes(&mut rig);
    let first = uploads(&mut rig, &frame);
    let before = rig.runtime.stats();
    let second = uploads(&mut rig, &frame);
    assert_eq!(second, first);
    assert_eq!(second, cold_uploads(&frame, 255));
    assert_eq!(work(before, rig.runtime.stats()), [0, 4, 0, 2]);
}

#[test]
fn editing_one_float_splits_equal_bytes_and_repacks_only_the_changed_block() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    let first = uploads(&mut rig, &frame);
    assert_eq!(rig.build(&frame).unwrap().constants_use().shared, 1);
    let before = rig.runtime.stats();
    change_one_float(&mut frame);
    let second = uploads(&mut rig, &frame);
    assert_ne!(second, first);
    assert_eq!(second, cold_uploads(&frame, 255));
    assert_eq!(work(before, rig.runtime.stats()), [1, 3, 0, 2]);
}

#[test]
fn equivalent_keyword_sets_reuse_retained_selections() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    std::sync::Arc::make_mut(&mut frame.globals).keywords =
        vec!["UNUSED_A".to_owned(), "UNUSED_B".to_owned()];
    uploads(&mut rig, &frame);
    let before = rig.runtime.stats();
    std::sync::Arc::make_mut(&mut frame.globals)
        .keywords
        .reverse();
    let actual = uploads(&mut rig, &frame);
    assert_eq!(actual, cold_uploads(&frame, 255));
    assert_eq!(work(before, rig.runtime.stats()), [0, 4, 0, 2]);
}

#[test]
fn changing_one_material_keyword_reselects_only_its_draws() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    uploads(&mut rig, &frame);
    let before = rig.runtime.stats();
    frame
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .keywords
        .push("UNUSED".to_owned());
    let actual = uploads(&mut rig, &frame);
    assert_eq!(actual, cold_uploads(&frame, 255));
    assert_eq!(work(before, rig.runtime.stats()), [0, 4, 1, 1]);
}

#[test]
fn resizing_a_target_reselects_only_its_record() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    uploads(&mut rig, &frame);
    let before = rig.runtime.stats();
    frame.render_textures[0].size = [12, 8];
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 255));
    assert_eq!(work(before, rig.runtime.stats()), [0, 4, 1, 1]);
}

#[test]
fn replacing_a_texture_generation_reselects_only_its_reader() {
    let mut rig = noop();
    let frame = two_passes(&mut rig);
    uploads(&mut rig, &frame);
    let before = rig.runtime.stats();
    put_albedo(&mut rig, 64);
    assert_eq!(uploads(&mut rig, &frame), cold_uploads(&frame, 64));
    assert_eq!(work(before, rig.runtime.stats()), [0, 4, 1, 1]);
    assert_eq!(described(before, rig.runtime.stats()), [1, 0, 1]);
}

fn rgba(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<Vec<u8>> {
    rig.run(frame, &[(TARGET, 0, 0), (OTHER, 0, 0)]).unwrap()
}

#[test]
fn retained_builds_match_cold_rgba_after_value_and_structural_changes() {
    let mut rig = Rig::new();
    let mut frame = two_passes(&mut rig);
    let first = rgba(&mut rig, &frame);
    let mut measured = Vec::new();
    for phase in 0..3 {
        match phase {
            1 => change_one_float(&mut frame),
            2 => frame.render_textures[0].size = [12, 8],
            _ => {}
        }
        let before = rig.runtime.stats();
        let actual = rgba(&mut rig, &frame);
        measured.push(work(before, rig.runtime.stats()));
        let mut cold = Rig::new();
        two_passes(&mut cold);
        assert_eq!(actual, rgba(&mut cold, &frame), "phase {phase}");
        if phase == 0 {
            assert_eq!(actual, first);
        } else {
            assert_ne!(actual[0], first[0]);
        }
    }
    assert_eq!(measured, [[0, 4, 0, 2], [1, 3, 0, 2], [0, 4, 1, 1]]);
}

#[test]
fn retained_descriptions_match_cold_rgba_across_resource_generations() {
    let mut rig = Rig::new();
    let frame = two_passes(&mut rig);
    let first = rgba(&mut rig, &frame);
    let mut measured = Vec::new();
    for red in [255, 64] {
        let before = rig.runtime.stats();
        let mut cold = Rig::new();
        two_passes(&mut cold);
        if red != 255 {
            put_albedo(&mut rig, red);
            put_albedo(&mut cold, red);
        }
        let actual = rgba(&mut rig, &frame);
        assert_eq!(actual, rgba(&mut cold, &frame));
        assert_eq!(actual[0], first[0]);
        assert_eq!(actual[1] == first[1], red == 255);
        measured.push(described(before, rig.runtime.stats()));
    }
    assert_eq!(measured, [[0, 0, 0], [1, 0, 1]]);
}

#[test]
fn offscreen_handoff_reuses_operation_capacity_and_matches_cold_rgba_and_order() {
    let mut warm = Rig::new();
    let frame = two_passes(&mut warm);
    let first = handoff_pixels(&mut warm, &frame);
    let before = warm.runtime.stats().offscreen_operation_list_growths;
    assert!(before > 0, "the cold packet allocated its operation list");
    let second = handoff_pixels(&mut warm, &frame);
    let mut cold = Rig::new();
    two_passes(&mut cold);
    assert_eq!(second, handoff_pixels(&mut cold, &frame));
    assert_eq!(first, second);
    assert_eq!(
        warm.runtime.stats().offscreen_operation_list_growths - before,
        0
    );
}

#[derive(Debug, PartialEq, Eq)]
enum HandoffWork {
    Upload(Vec<u8>),
    Draws(usize),
    Readback {
        bytes_per_row: u32,
        rows_per_image: u32,
    },
}

fn handoff_pixels(
    rig: &mut Rig,
    frame: &OffscreenFrame,
) -> (Vec<(RasterId, HandoffWork)>, Vec<Vec<u8>>) {
    let mut operations = rig.build(frame).unwrap();
    let images = [TARGET, OTHER].map(|texture| operations.read_back(texture, 0, 0).unwrap());
    let ordered: Vec<_> = operations
        .operations()
        .iter()
        .map(|op| {
            let work = match &op.work {
                TypedWork::Upload { bytes, .. } => HandoffWork::Upload(bytes.clone()),
                TypedWork::Draws { draws, .. } => HandoffWork::Draws(draws.len()),
                TypedWork::ReadbackTexture {
                    bytes_per_row,
                    rows_per_image,
                    ..
                } => HandoffWork::Readback {
                    bytes_per_row: *bytes_per_row,
                    rows_per_image: *rows_per_image,
                },
                work => panic!("unexpected operation: {work:?}"),
            };
            (op.id, work)
        })
        .collect();
    let recording = rig.gpu.authority.begin(&rig.gpu.device).unwrap();
    let admitted = operations.into_pending().admit(&recording).unwrap();
    assert!(admitted.ids().eq(ordered.iter().map(|(id, _)| *id)));
    admitted
        .prepare_authored(recording)
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    (
        ordered,
        images
            .into_iter()
            .map(|image| image.bytes(&rig.gpu.device))
            .collect(),
    )
}

#[test]
fn repeated_records_prepare_each_material_only_once_per_build() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    let pair = frame.records.clone();
    let repeats = 16;
    for _ in 1..repeats {
        frame.records.extend(pair.iter().cloned());
    }

    // The first build prepares each material once; the keyword sets last across builds, so an
    // unchanged frame prepares none again.
    for prepared in [frame.materials.len(), 0] {
        let metrics = BuildMetrics::default();
        let operations = rig
            .state
            .build_measured(&mut rig.runtime, &rig.arena, &frame, Some(&metrics))
            .unwrap();
        assert_eq!(operations.planned_draws(), repeats * frame.materials.len());
        assert_eq!(metrics.material_preparations.get(), prepared);
    }
}

#[path = "retained_cold_cases.rs"]
mod cold_equivalence_cases;

#[path = "retained_camera.rs"]
mod camera_planning;

#[test]
fn malformed_public_slot_mapping_refuses_before_clobbering_warm_retained_records() {
    use worldrunner_render_program::unity::offscreen::{BuildKind, BuildOffer};

    let mut rig = noop();
    let frame = two_passes(&mut rig);
    let cold = uploads(&mut rig, &frame);
    let before = rig.runtime.stats();
    let refusal = rig
        .state
        .build_offer(
            &mut rig.runtime,
            &rig.arena,
            &frame,
            BuildOffer {
                kind: BuildKind::Sync,
                record_slots: Some(worldrunner_render_program::unity::offscreen::RecordSlots {
                    original_len: 2,
                    ordinals: &[0, 0],
                }),
                retain_selections: true,
                ..BuildOffer::default()
            },
            None,
        )
        .err()
        .expect("malformed slot mapping must be refused");
    assert!(refusal.record.is_none());
    assert!(refusal.error.is_frame_wide());
    assert_eq!(rig.runtime.stats(), before);
    assert_eq!(uploads(&mut rig, &frame), cold);
    assert_eq!(rig.runtime.stats().plans_reused - before.plans_reused, 2);
}

#[path = "retained_lists.rs"]
mod list_reuse;

#[path = "retained_shared_dependencies.rs"]
mod shared_dependencies;

fn frame_globals(frame: &mut OffscreenFrame) {
    std::sync::Arc::make_mut(&mut frame.globals)
        .values
        .values
        .set("_Time", PropertyValue::Vector([2.0; 4]));
    frame.cameras.get_mut(&CAMERA).unwrap().values.values.set(
        "_WorldSpaceCameraPos",
        PropertyValue::Vector([2.0, 3.0, 4.0, 1.0]),
    );
}

#[test]
fn unread_time_and_camera_changes_keep_selections_and_packed_blocks() {
    let mut rig = Rig::new();
    let mut frame = two_passes(&mut rig);
    let first = rgba(&mut rig, &frame);
    let before = rig.runtime.stats();
    frame_globals(&mut frame);
    let warm = rgba(&mut rig, &frame);
    let mut cold = Rig::new();
    two_passes(&mut cold);
    assert_eq!(warm, rgba(&mut cold, &frame));
    assert_eq!(warm, first);
    assert_eq!(work(before, rig.runtime.stats()), [0, 4, 0, 2]);
}

#[test]
fn changing_a_write_only_targets_sampler_generation_keeps_its_draws() {
    let mut rig = noop();
    let mut frame = two_passes(&mut rig);
    let first = uploads(&mut rig, &frame);
    let before = rig.runtime.stats();
    frame.render_textures[0].generation += 1;
    assert_eq!(uploads(&mut rig, &frame), first);
    assert_eq!(work(before, rig.runtime.stats()), [0, 4, 0, 2]);
}

const SEPARATE_MESH: MeshId = MeshId(12);

fn with_state_read(rig: &mut Rig) -> OffscreenFrame {
    let mut frame = two_passes(rig);
    let mut shader = camera_passes();
    shader.shader.parsed.sub_shaders[0].passes[0].state.blend[0].color_mask =
        named(15.0, "_FrameColorMask");
    rig.state.add_shader(
        SHADER,
        ProgramShader::new(shader.shader, shader.chunks).unwrap(),
    );
    frame.renderers.get_mut(&RendererId(2)).unwrap().mesh = SEPARATE_MESH;
    set_separate_mesh(rig, 0.5);
    set_color_mask(&mut frame, 15.0);
    frame
}

fn set_color_mask(frame: &mut OffscreenFrame, mask: f32) {
    std::sync::Arc::make_mut(&mut frame.globals)
        .values
        .values
        .set("_FrameColorMask", PropertyValue::Float(mask));
}

fn set_separate_mesh(rig: &mut Rig, depth: f32) {
    rig.state
        .set_mesh(&mut rig.runtime, SEPARATE_MESH, &quad(depth))
        .unwrap();
}

#[test]
fn a_global_state_read_and_a_mesh_replacement_reselect_only_their_draws() {
    let mut rig = Rig::new();
    let mut frame = with_state_read(&mut rig);
    let first = rgba(&mut rig, &frame);
    let before_state = rig.runtime.stats();
    set_color_mask(&mut frame, 0.0);
    let changed_state = rgba(&mut rig, &frame);
    assert_ne!(changed_state[0], first[0]);
    assert_eq!(changed_state[1], first[1]);
    assert_eq!(work(before_state, rig.runtime.stats()), [0, 4, 1, 1]);

    let before_mesh = rig.runtime.stats();
    set_separate_mesh(&mut rig, 0.25);
    let changed_mesh = rgba(&mut rig, &frame);
    assert_eq!(work(before_mesh, rig.runtime.stats()), [0, 4, 1, 1]);
    let mut cold = Rig::new();
    with_state_read(&mut cold);
    set_separate_mesh(&mut cold, 0.25);
    assert_eq!(changed_mesh, rgba(&mut cold, &frame));
}

#[test]
fn unchanged_selections_skip_per_read_validation() {
    let mut rig = noop();
    let frame = with_state_read(&mut rig);
    uploads(&mut rig, &frame);
    let before = rig.runtime.stats();
    let warm = measured_build(&mut rig, &frame.clone());
    assert_eq!(work(before, rig.runtime.stats()), [0, 4, 0, 2]);
    assert_eq!(warm.selection_read_comparisons.get(), 0);
}

#[test]
fn adding_and_removing_a_material_state_override_reselects_only_its_reader() {
    let mut rig = Rig::new();
    let frame = with_state_read(&mut rig);
    let original = rgba(&mut rig, &frame);
    let mut edited = frame.clone();
    edited
        .materials
        .get_mut(&MaterialId(1))
        .unwrap()
        .properties
        .values
        .set("_FrameColorMask", PropertyValue::Float(0.0));
    let before = rig.runtime.stats();
    let changed = rgba(&mut rig, &edited);
    assert_ne!(changed[0], original[0]);
    assert_eq!(changed[1], original[1]);
    assert_eq!(work(before, rig.runtime.stats()), [0, 4, 1, 1]);
    let before = rig.runtime.stats();
    assert_eq!(rgba(&mut rig, &frame), original);
    assert_eq!(work(before, rig.runtime.stats()), [0, 4, 1, 1]);
}
