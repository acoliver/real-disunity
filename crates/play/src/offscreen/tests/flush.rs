//! The synchronous GPU flush on a real adapter (lavapipe in CI): a camera render into a height
//! map, a dispatch that copies it into a compute buffer, and the bytes the world gets back.
//!
//! The kernel is the shape of the terrain read-back: it reads an R16 float render texture and
//! writes a storage buffer, and a vector in a constant buffer scales the values. It is stored as
//! a serialized compute shader object in a synthetic data directory and reaches the host through
//! the player's decoder, so the flush runs a kernel built the way a player's are. Every expected
//! value comes from the tint, the clear color and the scale, not from the output.

use std::collections::BTreeMap;
use std::path::Path;

use glam::{Quat, Vec3};
use worldrunner_world_simulation::graphics::{
    ComputeBufferId, ComputeShaderId, MaterialId, OffscreenWork, PropertyValue, RenderTextureId,
    ShaderProperties,
};
use worldrunner_world_simulation::presentation::Camera;
use worldrunner_world_simulation::{ComponentHandle, MeshRenderer, ObjectHandle, World};

use super::super::adapter::OffscreenAdapter;
use super::super::compute::ComputeAdapter;
use super::super::defaults::{DefaultTexture, StandInLook};
use super::super::flush::{FlushOutcome, FrameBuild, OffscreenHost, PendingBuild};
use super::super::frame::Settings;
use super::super::kernels::PlayerKernels;
use super::gpu::{
    BareQuad, MESH, Quad, SIDE, Synthetic, gpu, gpu_with_budget, shader, target, vector,
};
use super::kernels::{copy_object, text_object, write_compute};
use super::support::{
    camera, compute_buffer, compute_shader, dispatch, render_texture, renderer_with, snapshot,
    world,
};

/// `GraphicsFormat` 45, one 16-bit float channel.
pub(in crate::offscreen) const HEIGHT: u32 = 45;
/// The red the camera's material draws over the left half, and the red it clears to.
pub(in crate::offscreen) const DRAWN: f32 = 0.5;
pub(in crate::offscreen) const CLEAR: f32 = 0.25;
/// What the kernel multiplies every height by.
const SCALE: f32 = 2.0;

/// A host whose kernels are read from the compute shader objects under `directory`.
pub(in crate::offscreen) fn host(directory: &Path) -> OffscreenHost {
    let settings = Settings {
        light_modes: vec!["Alpha".to_owned()],
        ..Settings::default()
    };
    host_with(directory, settings)
}

/// As `host`, on a runtime that may hold `budget` bytes.
pub(in crate::offscreen) fn host_with_budget(directory: &Path, budget: u64) -> OffscreenHost {
    let settings = Settings {
        light_modes: vec!["Alpha".to_owned()],
        ..Settings::default()
    };
    host_on(directory, settings, gpu_with_budget(budget))
}

pub(super) fn host_with(directory: &Path, settings: Settings) -> OffscreenHost {
    host_on(directory, settings, gpu())
}

fn host_on(directory: &Path, settings: Settings, gpu: super::gpu::Gpu) -> OffscreenHost {
    host_over(
        directory,
        OffscreenAdapter::with_supply(Synthetic, settings),
        gpu,
    )
}

/// A host whose adapter uploads no block-compressed texture as blocks, as one on a device without
/// block compression does.
pub(super) fn host_without_blocks(directory: &Path) -> OffscreenHost {
    let settings = Settings {
        light_modes: vec!["Alpha".to_owned()],
        ..Settings::default()
    };
    let adapter = OffscreenAdapter::with_supply(Synthetic, settings).with_block_sources(false);
    host_over(directory, adapter, gpu())
}

/// A host that registers only `defaults` of the default textures, as one without the grey does.
fn host_holding(
    directory: &Path,
    settings: Settings,
    defaults: &[DefaultTexture],
) -> OffscreenHost {
    host_over(
        directory,
        OffscreenAdapter::with_supply(Synthetic, settings).with_default_textures(defaults),
        gpu(),
    )
}

fn host_over(directory: &Path, adapter: OffscreenAdapter, gpu: super::gpu::Gpu) -> OffscreenHost {
    OffscreenHost::new(
        gpu.runtime,
        gpu.arena,
        adapter,
        ComputeAdapter::new(PlayerKernels::new(directory)),
    )
}

/// A camera that clears to `CLEAR` in red and draws `DRAWN` over the left half of its target.
pub(super) fn camera_render(world: &mut World, into: RenderTextureId) {
    camera_render_of(world, into, "camera");
}

/// As `camera_render`, with the shader the file `shader_file` names.
fn camera_render_of(world: &mut World, into: RenderTextureId, shader_file: &str) {
    let (camera, _) = camera_and_renderer(world, shader_file);
    record_render(world, camera, into);
}

/// One camera render into each of `into`, after a camera and a renderer was made for each: every
/// render draws every renderer, as a renderer exists when the render is recorded.
pub(super) fn camera_renders(world: &mut World, into: &[RenderTextureId]) {
    let cameras: Vec<_> = into
        .iter()
        .map(|_| camera_and_renderer(world, "camera").0)
        .collect();
    for (camera, target) in cameras.into_iter().zip(into) {
        record_render(world, camera, *target);
    }
}

pub(in crate::offscreen) fn record_render(
    world: &mut World,
    camera: ComponentHandle,
    target: RenderTextureId,
) {
    world
        .record_offscreen(OffscreenWork::CameraRender { camera, target })
        .unwrap();
}

/// A camera that clears to `CLEAR` in red, and a renderer that draws `DRAWN` over the left half of
/// the target with the shader the file `shader_file` names.
pub(in crate::offscreen) fn camera_and_renderer(
    world: &mut World,
    shader_file: &str,
) -> (ComponentHandle, MaterialId) {
    let camera = camera(
        world,
        Camera {
            background: [f64::from(CLEAR), 0.0, 1.0, 1.0],
            ..Camera::default()
        },
        Vec3::ZERO,
        Quat::IDENTITY,
    );
    let shader = shader(world, shader_file);
    let material = world.create_material(shader).unwrap();
    vector(world, material, "_Tint", [DRAWN, 0.0, 0.0, 1.0]);
    half_quad(world, material, -0.5);
    (camera, material)
}

pub(in crate::offscreen) fn half_quad(
    world: &mut World,
    material: MaterialId,
    centre: f32,
) -> ObjectHandle {
    let mut block = ShaderProperties::default();
    block
        .set(PropertyValue::Vector(
            "_Place".into(),
            [0.5, 1.0, centre, 0.0],
        ))
        .unwrap();
    let placed = MeshRenderer {
        material_count: 1,
        slot_materials: vec![Some(material)],
        property_block: Some(block),
        slot_blocks: std::collections::BTreeMap::new(),
        ..MeshRenderer::default()
    };
    renderer_with(world, (0, true), MESH, placed)
}

/// A compute shader the kernels are found for, scaling by `SCALE`.
pub(super) fn scaling(world: &mut World) -> ComputeShaderId {
    let shader = compute_shader(world, "heights");
    world
        .set_compute_property(
            shader,
            None,
            PropertyValue::Vector("_Scale".into(), [SCALE, 0.0, 0.0, 0.0]),
        )
        .unwrap();
    shader
}

pub(super) fn floats(world: &World, buffer: ComputeBufferId) -> Vec<f32> {
    world
        .compute_buffer(buffer)
        .unwrap()
        .contents
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
        .collect()
}

/// The values the kernel writes for a height map the camera drew: the left two columns of each
/// row are drawn, the rest cleared.
pub(super) fn expected() -> Vec<f32> {
    (0..SIDE * SIDE)
        .map(|index| {
            if index % SIDE < SIDE / 2 {
                DRAWN * SCALE
            } else {
                CLEAR * SCALE
            }
        })
        .collect()
}

fn assert_send<T: Send>() {}

/// The offscreen build is to run on its own thread, so the host that owns it has to move there.
#[test]
fn offscreen_host_is_send() {
    assert_send::<OffscreenHost>();
}

/// The build half of a frame is to run on its own thread, so what crosses the cut has to move
/// there: the pending build and the finished build both have to be `Send`.
#[test]
fn a_pending_build_is_send() {
    assert_send::<PendingBuild>();
    assert_send::<FrameBuild>();
}

#[test]
fn a_camera_render_into_a_height_map_then_a_dispatch_that_copies_it_writes_the_buffer_back() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    let heights = target(&mut world, HEIGHT);
    camera_render(&mut world, heights);
    let shader = scaling(&mut world);
    let buffer = compute_buffer(&mut world, SIDE * SIDE);
    dispatch(&mut world, shader, (heights, buffer), [2, 2, 1]);
    let snapshot = snapshot(&mut world);

    let outcome = host.flush(&snapshot, &Quad).unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    assert_eq!(outcome.writes.len(), 1);
    outcome.apply(&mut world).unwrap();

    // Left columns: 0.5 * 2 = 1, right columns: 0.25 * 2 = 0.5, all exact in 16-bit floats.
    assert_eq!(floats(&world, buffer), expected());
    assert_eq!(
        floats(&world, buffer).iter().filter(|v| **v != 0.0).count(),
        16,
        "every height is non-zero"
    );
}

#[test]
fn work_runs_in_the_order_it_was_called() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    let heights = target(&mut world, HEIGHT);
    let shader = scaling(&mut world);
    let (before, after) = (
        compute_buffer(&mut world, SIDE * SIDE),
        compute_buffer(&mut world, SIDE * SIDE),
    );
    // The first dispatch reads the height map before the camera draws it, the second after.
    dispatch(&mut world, shader, (heights, before), [2, 2, 1]);
    camera_render(&mut world, heights);
    dispatch(&mut world, shader, (heights, after), [2, 2, 1]);
    let snapshot = snapshot(&mut world);

    let outcome = host.flush(&snapshot, &Quad).unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    let written: Vec<_> = outcome.writes.iter().map(|write| write.id).collect();
    assert_eq!(written, [after], "the first buffer still holds zeros");
    outcome.apply(&mut world).unwrap();
    assert_eq!(floats(&world, before), vec![0.0; 16]);
    assert_eq!(floats(&world, after), expected());
}

#[test]
fn a_flush_with_no_work_writes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    let snapshot = snapshot(&mut world);
    let outcome = host.flush(&snapshot, &Quad).unwrap();
    assert!(outcome.writes.is_empty() && outcome.report.failures.is_empty());
}

/// A flush of four dispatches that cannot run, each for a different cause.
fn unrunnable_flush() -> FlushOutcome {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    write_compute(directory.path(), "text", vec![(1, text_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    let heights = target(&mut world, HEIGHT);
    camera_render(&mut world, heights);
    let buffer = compute_buffer(&mut world, SIDE * SIDE);
    // A shader whose file is not in the data directory, and one compiled for GLSL only.
    let unknown = compute_shader(&mut world, "missing");
    dispatch(&mut world, unknown, (heights, buffer), [2, 2, 1]);
    let text = compute_shader(&mut world, "text");
    dispatch(&mut world, text, (heights, buffer), [2, 2, 1]);
    // A kernel that names a texture the dispatch does not set.
    let bare = scaling(&mut world);
    world
        .bind_compute_buffer(bare, 0, "_Output".into(), buffer)
        .unwrap();
    world.dispatch_compute(bare, 0, [2, 2, 1]).unwrap();
    // A kernel with no buffer bound to the name it declares.
    let loose = scaling(&mut world);
    world
        .set_compute_property(
            loose,
            Some(0),
            PropertyValue::Texture(
                "_Heights".into(),
                super::support::texture_slot(
                    worldrunner_world_simulation::graphics::TextureRef::Render(heights),
                ),
            ),
        )
        .unwrap();
    world.dispatch_compute(loose, 0, [2, 2, 1]).unwrap();
    let snapshot = snapshot(&mut world);

    host.flush(&snapshot, &Quad).unwrap()
}

#[test]
fn a_dispatch_that_cannot_run_is_left_out_by_the_name_of_the_cause() {
    let outcome = unrunnable_flush();
    let failures: Vec<_> = outcome
        .report
        .failures
        .iter()
        .map(|(name, count)| (name.as_str(), *count))
        .collect();
    assert_eq!(
        failures,
        [
            ("dispatch:MissingTexture", 1),
            ("dispatch:NoCompiledCode", 1),
            ("dispatch:UnboundBuffer", 1),
            ("dispatch:Unreadable", 1),
        ]
    );
    assert!(outcome.writes.is_empty());
    assert!(outcome.writes.is_empty());
}

#[test]
fn the_trace_of_a_dispatch_that_cannot_run_names_the_cause_and_what_was_unset() {
    let outcome = unrunnable_flush();
    let outcomes: Vec<_> = outcome
        .report
        .traces
        .iter()
        .map(|trace| trace.outcome.as_str())
        .collect();
    assert_eq!(
        outcomes,
        [
            "Unreadable",
            "NoCompiledCode",
            "MissingTexture",
            "UnboundBuffer"
        ]
    );
    assert_eq!(
        outcome.report.traces[2].textures[0].source, "unset",
        "the kernel declares a texture the dispatch never set"
    );
    assert!(outcome.report.traces.iter().all(|trace| !trace.read_back));
}

/// A flush of a camera render, a dispatch that reads it and the buffer it writes.
fn traced_flush() -> (FlushOutcome, ComputeBufferId) {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    let heights = target(&mut world, HEIGHT);
    camera_render(&mut world, heights);
    let shader = scaling(&mut world);
    let buffer = compute_buffer(&mut world, SIDE * SIDE);
    dispatch(&mut world, shader, (heights, buffer), [2, 2, 1]);
    let snapshot = snapshot(&mut world);

    let outcome = host.flush(&snapshot, &Quad).unwrap();
    (outcome, buffer)
}

#[test]
fn the_report_traces_what_a_dispatch_was_bound_to_and_what_came_back() {
    let (outcome, _) = traced_flush();
    let [trace] = outcome.report.traces.as_slice() else {
        panic!("one dispatch, one trace: {:?}", outcome.report.traces);
    };
    assert_eq!(
        (trace.shader.as_str(), trace.kernel.as_str()),
        ("heights", "Copy")
    );
    assert_eq!(
        trace.variant,
        "variant 0 of 1 for no keywords, thread group size [2, 2, 1]"
    );
    assert_eq!(
        (trace.groups, trace.thread_group),
        ([2, 2, 1], Some([2, 2, 1]))
    );
    assert_eq!(trace.constants, ["_Scale=[2.0, 0.0, 0.0, 0.0]"]);
    assert!(trace.constants_missing.is_empty());
    assert_eq!(trace.textures_set, ["_Heights"]);
    assert_eq!(trace.outcome, "ran");
    assert!(trace.read_back);
}

#[test]
fn the_trace_says_what_the_cameras_drew_into_the_texture_a_dispatch_reads() {
    let (outcome, _) = traced_flush();
    let [trace] = outcome.report.traces.as_slice() else {
        panic!("one dispatch, one trace");
    };
    let [texture] = trace.textures.as_slice() else {
        panic!("one texture: {:?}", trace.textures);
    };
    assert_eq!(texture.name, "_Heights");
    assert_eq!(texture.source, "render");
    assert!(texture.resolved);
    assert_eq!(
        (
            texture.camera_renders,
            texture.camera_draws,
            texture.camera_unmatched
        ),
        (1, 1, 0),
        "one camera drew one renderer into the height map before the dispatch"
    );
}

#[test]
fn the_trace_counts_the_non_zero_words_of_the_buffer_before_and_after() {
    let (outcome, buffer) = traced_flush();
    let [trace] = outcome.report.traces.as_slice() else {
        panic!("one dispatch, one trace");
    };
    let [output] = trace.buffers.as_slice() else {
        panic!("one buffer: {:?}", trace.buffers);
    };
    assert_eq!((output.name.as_str(), output.id), ("_Output", Some(buffer)));
    assert_eq!(output.bytes, 4 * (SIDE * SIDE) as usize);
    assert_eq!(output.nonzero_before, 0);
    assert_eq!(output.nonzero_after, Some(16));
}

#[test]
fn the_trace_reads_as_report_lines() {
    let (outcome, _) = traced_flush();
    let [trace] = outcome.report.traces.as_slice() else {
        panic!("one dispatch, one trace");
    };
    assert_eq!(
        trace.lines(),
        [
            "dispatch heights.Copy (variant 0 of 1 for no keywords, thread group size [2, 2, 1]) \
             groups [2, 2, 1], world thread group Some([2, 2, 1]): ran, read back true",
            "  constants set [_Scale=[2.0, 0.0, 0.0, 0.0]], without a value []",
            "  textures set [_Heights]",
            "  texture _Heights from render, on the GPU true, camera renders before 1 drew 1 left out 0 \
             for want of a pass, 0 for want of a texture and 0 for want of a mesh channel",
            "    after the operations before the dispatch: 16 texels, 16 non-zero, values [0.25, 0.5]",
            "    right before the dispatch: 16 texels, 16 non-zero, values [0.25, 0.5]",
            "    camera CameraId(0) drew 1 into color Some(R16Float) depth None, states \
             [(\"cull None, depth test GreaterEqual write true, color mask RGBA, blend off\", 1)], \
             without a value []",
            "    setup: viewport [4, 4], color clear [0.25, 0.0, 1.0, 1.0] (Some(R16Float)), depth \
             no depth (None)",
            "    program shader 4294967296 pass 0: 1 draws, 4 vertices, clip positions inside 0, \
             outside 0, behind 0, as transposes inside 0, outside 0, behind 0, without positions 0, \
             without matrices 1; vertex constants without a value [], zero []; fragment constants \
             without a value [], zero []; triangles 0 (behind the camera 0, outside the clip \
             volume 0, without area 0; wound counter-clockwise in clip space with Y up 0, \
             clockwise 0; culled by the state 0, drawn 0); fragment constants with no value or \
             zero, by where they came from []; textures []",
            "    test render: 8 of 16 texels differ from the clear ([0.3125, 0.6875, 0.4375, 0.8125])",
            "    test render with cull None: 8 of 16 texels differ from the clear ([0.3125, 0.6875, 0.4375, 0.8125])",
            "    test render with blend off: 8 of 16 texels differ from the clear ([0.3125, 0.6875, 0.4375, 0.8125])",
            "    test render with depth test Always: 8 of 16 texels differ from the clear ([0.3125, 0.6875, 0.4375, 0.8125])",
            "    test render with a fragment stage that writes a constant: 8 of 16 texels differ from the clear ([0.3125, 0.6875, 0.4375, 0.8125])",
            "    test render with cull None, blend off and depth test Always: 8 of 16 texels differ from the clear ([0.3125, 0.6875, 0.4375, 0.8125])",
            "    test render with cull None, blend off, depth test Always and a constant fragment stage: 8 of 16 texels differ from the clear ([0.3125, 0.6875, 0.4375, 0.8125])",
            "  buffer _Output 64 bytes, non-zero words 0 before, Some(16) after",
        ]
    );
}

#[test]
fn a_dispatch_before_any_camera_wrote_the_height_map_reads_back_zeros_and_says_so() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    let heights = target(&mut world, HEIGHT);
    let shader = scaling(&mut world);
    let buffer = compute_buffer(&mut world, SIDE * SIDE);
    dispatch(&mut world, shader, (heights, buffer), [2, 2, 1]);
    camera_render(&mut world, heights);
    let snapshot = snapshot(&mut world);

    let outcome = host.flush(&snapshot, &Quad).unwrap();
    assert!(outcome.writes.is_empty(), "zeros over zeros change nothing");
    let [trace] = outcome.report.traces.as_slice() else {
        panic!("one dispatch, one trace");
    };
    assert_eq!(trace.textures[0].camera_renders, 0);
    assert_eq!(trace.buffers[0].nonzero_after, Some(0));
    assert_eq!(trace.outcome, "ran");
    assert!(trace.read_back);
}

/// The heights a read-back writes when the camera draws a shader whose passes have no
/// `LightMode`: the camera counts such a pass as `Alpha`, so it draws and the buffer is filled
/// with the same predicted values; a camera that does not leaves the height map at the clear
/// color and the draws counted.
#[test]
fn a_camera_draws_a_shader_without_a_light_mode_only_when_untagged_passes_count_as_its_value() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let settings = |untagged: Option<&str>| Settings {
        light_modes: vec!["Alpha".to_owned()],
        untagged_light_mode: untagged.map(str::to_owned),
        ..Settings::default()
    };
    let run = |untagged: Option<&str>| {
        let mut host = host_with(directory.path(), settings(untagged));
        let mut world = world();
        let heights = target(&mut world, HEIGHT);
        camera_render_of(&mut world, heights, "untagged");
        let shader = scaling(&mut world);
        let buffer = compute_buffer(&mut world, SIDE * SIDE);
        dispatch(&mut world, shader, (heights, buffer), [2, 2, 1]);
        let snapshot = snapshot(&mut world);
        let outcome = host.flush(&snapshot, &Quad).unwrap();
        outcome.apply(&mut world).unwrap();
        (outcome, floats(&world, buffer))
    };

    let (outcome, heights) = run(Some("Alpha"));
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    assert_eq!(heights, expected());
    assert_eq!(outcome.report.traces[0].textures[0].camera_draws, 1);

    let (outcome, heights) = run(None);
    assert_eq!(
        outcome.report.failures.get("draw:NoPassForCamera"),
        Some(&1)
    );
    assert_eq!(
        heights,
        vec![CLEAR * SCALE; 16],
        "no draw: every texel is the clear color, scaled"
    );
    assert_eq!(outcome.report.traces[0].textures[0].camera_draws, 0);
    assert_eq!(outcome.report.traces[0].textures[0].camera_unmatched, 1);
}

/// What the camera render of `camera_render`, flushed with the compute pass that reads its
/// heights back, produced on a host with `defaults` of the default textures.
fn camera_flush(defaults: &[DefaultTexture]) -> (FlushOutcome, Vec<f32>) {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let settings = Settings {
        light_modes: vec!["Gamma".to_owned()],
        ..Settings::default()
    };
    let mut host = host_holding(directory.path(), settings, defaults);
    let mut world = world();
    let heights = target(&mut world, HEIGHT);
    camera_render(&mut world, heights);
    let shader = scaling(&mut world);
    let buffer = compute_buffer(&mut world, SIDE * SIDE);
    dispatch(&mut world, shader, (heights, buffer), [2, 2, 1]);
    let snapshot = snapshot(&mut world);
    let outcome = host.flush(&snapshot, &Quad).unwrap();
    outcome.apply(&mut world).unwrap();
    (outcome, floats(&world, buffer))
}

/// On a host without the grey default, a camera whose only draw samples `_Albedo`, which no layer
/// names and its shader does not declare, leaves that draw out and names the texture, and the
/// dispatch trace says how many draws the height map missed.
#[test]
fn a_camera_draw_whose_texture_nothing_names_is_counted_by_the_texture_and_not_by_the_record() {
    let (outcome, heights) = camera_flush(&[DefaultTexture::White, DefaultTexture::Black]);
    let report = &outcome.report;
    assert_eq!(report.failures.get("draw:MissingTexture"), Some(&1));
    assert_eq!(report.failures.get("record:MissingTexture"), None);
    assert_eq!(
        report.missing_textures,
        BTreeMap::from([("_Albedo".to_owned(), 1)])
    );
    assert_eq!(report.stand_ins.by_property, BTreeMap::new());
    assert_eq!(report.built, 1, "the camera render is kept");
    let texture = &report.traces[0].textures[0];
    assert_eq!(
        (
            texture.camera_renders,
            texture.camera_draws,
            texture.camera_missing_texture
        ),
        (1, 0, 1)
    );
    assert_eq!(texture.camera_unmatched, 0);
    assert_eq!(
        heights,
        vec![CLEAR * SCALE; 16],
        "no draw: every texel is the clear color, scaled"
    );
}

/// With the grey default registered, the same draw reads the grey 2D default: it is kept,
/// no failure names it, and the report counts it by the texture property.
#[test]
fn a_camera_draw_whose_texture_nothing_names_reads_the_grey_default_and_is_counted_so() {
    let (outcome, heights) = camera_flush(&DefaultTexture::ALL);
    let report = &outcome.report;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(report.missing_textures, BTreeMap::new());
    assert_eq!(
        report.stand_ins.by_property,
        BTreeMap::from([("_Albedo undeclared".to_owned(), 1)])
    );
    assert_eq!(report.built, 1, "the camera render is kept");
    let texture = &report.traces[0].textures[0];
    assert_eq!(
        (
            texture.camera_renders,
            texture.camera_draws,
            texture.camera_missing_texture
        ),
        (1, 1, 0)
    );
    // The Gamma pass paints the albedo times the tint over the left half. The grey texel is one
    // unorm byte, and the height map holds 16-bit floats, so the value is exact to one step of
    // those near 0.25, which is 2^-12.
    let grey = f32::from(DefaultTexture::Grey.texture(StandInLook::Declared).bytes[0]) / 255.0;
    let step = SCALE / 4096.0;
    let predicted: Vec<f32> = (0..SIDE * SIDE)
        .map(|index| {
            if index % SIDE < SIDE / 2 {
                grey * DRAWN * SCALE
            } else {
                CLEAR * SCALE
            }
        })
        .collect();
    for (index, (got, want)) in heights.iter().zip(&predicted).enumerate() {
        assert!(
            (got - want).abs() <= step,
            "texel {index}: {got} against {want}, within {step}"
        );
    }
    assert!(
        (heights[0] - DRAWN * SCALE).abs() > 0.1,
        "the draw reads grey, not white: {heights:?}"
    );
}

/// The heights a camera draws with `_Albedo` at the default its shader declares, which the
/// material leaves unset: the Gamma pass paints the albedo times the red tint of 0.5 over the
/// left half, so `white` gives 0.5 and `black` gives 0, each scaled by 2, over a clear color of
/// 0.25 scaled to 0.5.
fn heights_with_default(file: &str) -> (FlushOutcome, Vec<f32>) {
    heights_with_look(file, StandInLook::Declared)
}

/// As `heights_with_default`, with the host's default textures made in `look`.
fn heights_with_look(file: &str, look: StandInLook) -> (FlushOutcome, Vec<f32>) {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let settings = Settings {
        light_modes: vec!["Gamma".to_owned()],
        ..Settings::default()
    }
    .with_stand_in_look(look);
    let mut host = host_with(directory.path(), settings);
    let mut world = world();
    let heights = target(&mut world, HEIGHT);
    camera_render_of(&mut world, heights, file);
    let shader = scaling(&mut world);
    let buffer = compute_buffer(&mut world, SIDE * SIDE);
    dispatch(&mut world, shader, (heights, buffer), [2, 2, 1]);
    let snapshot = snapshot(&mut world);
    let outcome = host.flush(&snapshot, &Quad).unwrap();
    outcome.apply(&mut world).unwrap();
    (outcome, floats(&world, buffer))
}

#[test]
fn an_unset_texture_reads_the_white_its_shader_declares() {
    let (outcome, heights) = heights_with_default("default_white");
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    assert_eq!(heights, expected());
    assert_eq!(outcome.report.traces[0].textures[0].camera_draws, 1);
    assert_eq!(
        outcome.report.stand_ins.by_property,
        BTreeMap::from([("_Albedo unset".to_owned(), 1)])
    );
}

#[test]
fn an_unset_texture_reads_the_black_its_shader_declares() {
    let (outcome, heights) = heights_with_default("default_black");
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    let predicted: Vec<f32> = (0..SIDE * SIDE)
        .map(|index| {
            if index % SIDE < SIDE / 2 {
                0.0
            } else {
                CLEAR * SCALE
            }
        })
        .collect();
    assert_eq!(heights, predicted);
}

#[test]
fn the_magenta_look_reaches_the_texture_a_draw_reads_for_an_unset_property() {
    let (_, declared) = heights_with_default("default_black");
    let (outcome, magenta) = heights_with_look("default_black", StandInLook::Magenta);
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    // The pass paints the red of the albedo: the declared black gives 0 where the magenta, whose
    // red is 255, gives the 1 that white does.
    assert_ne!(declared, magenta, "the setting changed the bound texture");
    assert_eq!(magenta, expected());
}

#[test]
fn an_unset_texture_reads_the_bump_its_shader_declares() {
    let (outcome, heights) = heights_with_default("default_bump");
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.failures
    );
    // The pass paints the albedo times the red tint, so the red of the bump texel, 128 of 255,
    // shows. The height map holds 16-bit floats, so the value is exact to one step of those.
    let bump_red = f32::from(DefaultTexture::Bump.texture(StandInLook::Declared).bytes[0]) / 255.0;
    let step = SCALE / 4096.0;
    let predicted: Vec<f32> = (0..SIDE * SIDE)
        .map(|index| {
            if index % SIDE < SIDE / 2 {
                bump_red * DRAWN * SCALE
            } else {
                CLEAR * SCALE
            }
        })
        .collect();
    for (index, (got, want)) in heights.iter().zip(&predicted).enumerate() {
        assert!(
            (got - want).abs() <= step,
            "texel {index}: {got} against {want}, within {step}"
        );
    }
    assert_eq!(outcome.report.traces[0].textures[0].camera_draws, 1);
}

#[test]
fn an_unset_texture_whose_declared_default_the_table_does_not_list_leaves_the_draw_out() {
    let (outcome, heights) = heights_with_default("default_mystery");
    assert_eq!(outcome.report.failures.get("draw:MissingTexture"), Some(&1));
    assert_eq!(
        outcome.report.missing_textures,
        BTreeMap::from([("_Albedo".to_owned(), 1)])
    );
    assert_eq!(heights, vec![CLEAR * SCALE; 16]);
}

/// A camera whose mesh lacks the texture coordinates its shader reads draws with zeros for them,
/// and the report counts the draw by the channel and the input instead of as a failure.
#[test]
fn a_camera_draw_whose_mesh_lacks_a_channel_is_drawn_and_counted_by_the_channel() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    let heights = target(&mut world, HEIGHT);
    camera_render(&mut world, heights);
    let shader = scaling(&mut world);
    let buffer = compute_buffer(&mut world, SIDE * SIDE);
    dispatch(&mut world, shader, (heights, buffer), [2, 2, 1]);
    let snapshot = snapshot(&mut world);

    let outcome = host.flush(&snapshot, &BareQuad).unwrap();
    outcome.apply(&mut world).unwrap();
    let report = &outcome.report;
    assert_eq!(report.failures.get("draw:MissingChannel"), None);
    assert_eq!(report.failures.get("record:MissingChannel"), None);
    assert_eq!(report.missing_channels, BTreeMap::new());
    assert_eq!(
        report.defaulted_channels,
        BTreeMap::from([("channel 4 for input 1 as Float32x2".to_owned(), 1)])
    );
    let texture = &report.traces[0].textures[0];
    assert_eq!(
        (texture.camera_draws, texture.camera_missing_channel),
        (1, 0)
    );
    assert_eq!(floats(&world, buffer), expected());
}

#[test]
fn flushing_the_same_camera_render_again_holds_no_more_storage_than_the_first_flush_did() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    let heights = target(&mut world, HEIGHT);
    let mut held = Vec::new();
    for _ in 0..4 {
        camera_render(&mut world, heights);
        let snapshot = snapshot(&mut world);
        let outcome = host.flush(&snapshot, &Quad).unwrap();
        assert!(
            outcome.report.failures.is_empty(),
            "{:?}",
            outcome.report.failures
        );
        held.push(host.live_bytes());
    }
    assert!(held[0] > 0, "the first flush holds the height map");
    assert_eq!(
        held,
        vec![held[0]; 4],
        "the render texture and the constants buffer are reused: {held:?}"
    );
}

#[test]
fn a_render_texture_the_world_destroyed_gives_its_storage_back_at_the_next_flush() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    let mut held = Vec::new();
    let mut previous = None;
    for _ in 0..4 {
        // A temporary: each flush draws into a new render texture and the script destroys it
        // when the next frame begins.
        let heights = target(&mut world, HEIGHT);
        camera_render(&mut world, heights);
        if let Some(old) = previous.replace(heights) {
            world.destroy_render_texture(old).unwrap();
        }
        let snapshot = snapshot(&mut world);
        let outcome = host.flush(&snapshot, &Quad).unwrap();
        assert!(
            outcome.report.failures.is_empty(),
            "{:?}",
            outcome.report.failures
        );
        held.push(host.live_bytes());
    }
    // The destroyed texture goes back before the new one is made, and a finished flush leaves
    // nothing released but still counted, so every flush ends holding one render texture.
    assert!(held[0] > 0, "{held:?}");
    assert_eq!(held, vec![held[0]; 4], "{held:?}");
}

fn assert_budget_offer(profile: crate::update_timing::Profile, draws: usize) {
    let (rows, dropped) = profile.finish();
    assert_eq!(dropped, 0);
    let mut offers = rows
        .iter()
        .filter(|row| row.stage == "offscreen_build_metrics");
    let offer = offers.next().unwrap().detail.as_deref().unwrap();
    assert!(offers.next().is_none());
    for field in [
        "records_planned=1",
        "records_reused=0",
        &format!("draws_planned={draws}"),
        "lists_built=0",
        "lists_replayed=0",
        "replay_sync=1",
        "list_runs=-",
    ] {
        assert!(
            offer.split_whitespace().any(|word| word == field),
            "missing {field}: {offer}"
        );
    }
}

#[test]
fn a_render_texture_too_big_for_the_budget_is_dropped_and_the_rest_of_the_frame_runs() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    // The runtime may hold 64 MiB and this render texture alone is 64 MiB of RGBA8.
    let huge = render_texture(&mut world, [4096, 4096]);
    camera_render(&mut world, huge);
    let small = target(&mut world, HEIGHT);
    camera_render(&mut world, small);
    let snapshot = snapshot(&mut world);
    let profile = crate::update_timing::Profile::begin().unwrap();
    let outcome = host.flush(&snapshot, &Quad).unwrap();
    assert_budget_offer(profile, 2);
    assert_eq!(
        outcome.report.failures.get("rendertexture:Program"),
        Some(&1)
    );
    assert_eq!(
        outcome.report.failures.get("record:UnusableRenderTexture"),
        Some(&1)
    );
    let traces: Vec<_> = host.drain_traces().collect();
    let trace = traces.last().unwrap();
    assert_eq!((trace.records, trace.built), (2, 1));
    // One whole-frame refusal, then each of the two render textures built alone. The record that
    // remains is not built alone: no record allocates storage, so a budget cannot be its fault.
    assert_eq!(
        (trace.phases.refusals, trace.phases.probes),
        (1, 2),
        "{trace:?}"
    );
}

#[test]
fn render_textures_that_each_fit_the_budget_but_not_together_keep_the_first_and_search_no_record() {
    let directory = tempfile::tempdir().unwrap();
    write_compute(directory.path(), "heights", vec![(1, copy_object())]);
    let mut host = host(directory.path());
    let mut world = world();
    // Three render textures of 36 MB each: any one fits the 64 MiB budget and no two do.
    for _ in 0..3 {
        let part = render_texture(&mut world, [3000, 3000]);
        camera_render(&mut world, part);
    }
    let snapshot = snapshot(&mut world);
    let profile = crate::update_timing::Profile::begin().unwrap();
    let outcome = host.flush(&snapshot, &Quad).unwrap();
    assert_budget_offer(profile, 1);
    assert_eq!(
        outcome.report.failures.get("rendertexture:Program"),
        Some(&2)
    );
    let traces: Vec<_> = host.drain_traces().collect();
    let trace = traces.last().unwrap();
    assert_eq!((trace.records, trace.built), (3, 1));
    // The whole frame was refused once and the three render textures were built alone; none of
    // the records was, since a budget is no record's fault.
    assert_eq!(
        (trace.phases.refusals, trace.phases.probes),
        (1, 3),
        "{trace:?}"
    );
}

#[test]
fn a_render_texture_a_kernel_samples_is_paired_with_the_sample_type_it_declares() {
    let (outcome, _) = traced_flush();
    let pairings: Vec<_> = outcome
        .report
        .census
        .iter()
        .filter(|(name, _)| name.contains(" sampled as "))
        .map(|(name, count)| (name.as_str(), *count))
        .collect();
    assert_eq!(
        pairings,
        [("render texture format 45 sampled as Float D2", 1)]
    );
}
