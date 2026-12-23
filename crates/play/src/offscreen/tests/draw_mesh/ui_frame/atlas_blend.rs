//! Atlas blends use this frame's destination texels across scratch batches.

use crate::offscreen::{FrameWork, UiBatch, UiProgress};
use worldrunner_world_simulation::{ComponentHandle, World};

use super::super::{
    OffscreenHost, SyntheticShader, fixed, material as shader_material, no_cull, pass,
    synthetic_shader,
};
use super::globals::draw_list;
use super::{
    Camera, CanvasCamera, ComponentDesc, ObjectDesc, PlayerKernels, UiDraw, ZERO, draw, flat,
    frame_snapshot, host, material, plan, quad, read_atlas, scene, set_ui_queue, snapshot, stored,
};

#[test]
fn overlapping_atlas_slots_blend_at_the_overlay_tail() {
    let (mut world, _) = scene();
    check_overlap(&mut world, [None, None]);
}

#[test]
fn overlapping_atlas_slots_blend_at_one_camera_list() {
    let (mut world, _) = scene();
    let owner = camera_owner(&mut world);
    draw_list(&mut world, owner.camera, 1);
    check_overlap(&mut world, [Some(owner); 2]);
}

#[test]
fn overlapping_atlas_slots_blend_across_two_camera_lists() {
    let (mut world, _) = scene();
    let base = camera_owner(&mut world);
    let glow = camera_owner(&mut world);
    draw_list(&mut world, base.camera, 1);
    draw_list(&mut world, glow.camera, 2);
    check_overlap(&mut world, [Some(base), Some(glow)]);
}

fn check_overlap(world: &mut World, [base_owner, glow_owner]: [Option<CanvasCamera>; 2]) {
    let base = flat(world, [0.25, 0., 0., 1.]);
    let glow = shader_material(world, "translucent", [0., 0., 0.5, 0.5], [0.; 4]);
    set_ui_queue(world, base);
    set_ui_queue(world, glow);
    let mut base = quad(Some(material(world, base)), None, [1., 2., 3., 3.]);
    let mut glow = quad(Some(material(world, glow)), None, [2., 3., 3., 3.]);
    base.canvas_camera = base_owner;
    glow.canvas_camera = glow_owner;
    // Split the overlay case into runs too. The visible screen bounds overlap in every case.
    glow.clip_rect = [2, 3, 3, 3];
    let (plan, mut layers) = plan(vec![base, glow]);
    let [base, glow] = layers.runs.as_mut_slice() else {
        panic!("expected two separate runs");
    };
    assert_eq!(base.bounds, [1, 2, 3, 3]);
    assert_eq!(glow.bounds, [2, 3, 3, 3]);
    // The packer normally assigns disjoint slots. Force a partial overlap to exercise atlas loads.
    base.atlas = [1, 1, 3, 3];
    glow.atlas = [2, 2, 3, 3];

    let atlas = draw(world, &plan, &layers, &stored([]));
    let report = &atlas.outcome.report;
    assert!(report.failures.is_empty(), "{:?}", report.examples);
    assert_eq!(report.built_by_kind["DrawMesh"], 2);
    assert_eq!(atlas.at(0, 0), ZERO);
    assert_eq!(atlas.at(1, 1), [137, 0, 0, 255], "base only");
    assert_eq!(atlas.at(4, 4), [0, 0, 137, 128], "glow only");
    for y in 2..4 {
        for x in 2..4 {
            // Linear red 0.25 * 0.5 and blue 0.5 * 0.5 encode as sRGB 99 and 137.
            assert_eq!(
                atlas.at(x, y),
                [99, 0, 137, 128],
                "glow over base at ({x}, {y})"
            );
        }
    }
}

#[test]
fn two_cameras_blend_once_per_frame_in_the_shared_atlas() {
    check_frames(false);
}

#[test]
fn drained_and_live_camera_canvases_blend_once_per_frame_in_the_shared_atlas() {
    check_frames(true);
}

fn check_frames(drain_first: bool) {
    let (mut world, _) = scene();
    // Both cameras draw to the same screen coordinates and different packed slots.
    let red = canvas(&mut world, [0.5, 0., 0., 0.5]);
    let blue = canvas(&mut world, [0., 0., 0.5, 0.5]);
    let cameras = [&red, &blue].map(|draw| draw.canvas_camera.unwrap().camera);
    let (plan, layers) = plan(vec![red, blue]);
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(PlayerKernels::new(directory.path()));

    let first = draw_frame(&mut host, &mut world, &plan, &layers, cameras, drain_first);
    let second = draw_frame(&mut host, &mut world, &plan, &layers, cameras, drain_first);

    assert_eq!(
        second, first,
        "a second frame must not accumulate either blend"
    );
    let [width, height] = layers.atlas_size;
    let mut expected = vec![ZERO; (width * height) as usize];
    // SrcAlpha multiplies the lit RGB channel by 0.5, giving linear 0.25 (sRGB byte 137).
    // The shader writes alpha with the default One/Zero blend (unorm8 byte 128).
    assert_eq!(layers.runs.len(), 2);
    for (run, pixel) in layers.runs.iter().zip([[137, 0, 0, 128], [0, 0, 137, 128]]) {
        let [x, y, w, h] = run.atlas;
        for row in y..y + h {
            let start = (row * width + x) as usize;
            expected[start..start + w as usize].fill(pixel);
        }
    }
    assert_eq!(
        first, expected,
        "each packed slot must contain one blend over clear"
    );
}

fn camera_owner(world: &mut World) -> CanvasCamera {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    CanvasCamera {
        camera,
        layer: 0,
        world_per_pixel: 1.,
    }
}

fn canvas(world: &mut World, tint: [f32; 4]) -> UiDraw {
    let id = shader_material(world, "translucent", tint, [0.; 4]);
    set_ui_queue(world, id);
    let mut draw = quad(Some(material(world, id)), None, [3., 2., 2., 2.]);
    draw.canvas_camera = Some(camera_owner(world));
    draw
}

fn draw_frame(
    host: &mut OffscreenHost,
    world: &mut World,
    plan: &super::UiPresentation,
    layers: &super::UiLayers,
    [first, second]: [ComponentHandle; 2],
    drain_first: bool,
) -> Vec<[u8; 4]> {
    let meshes = stored([]);
    let mut progress = UiProgress::default();
    draw_list(world, first, 1);
    let batch = if drain_first {
        let flush = host
            .flush_work(
                FrameWork {
                    snapshot: &snapshot(world),
                    ui: None,
                    batch: UiBatch::Prefix(&mut progress),
                },
                &meshes,
            )
            .expect("synchronous prefix");
        assert!(
            flush.report.failures.is_empty(),
            "{:?}",
            flush.report.examples
        );
        assert!(!flush.report.built_by_kind.contains_key("DrawMesh"));
        assert!(progress.has_draws(), "capture the first camera's list");
        UiBatch::Final(&progress)
    } else {
        UiBatch::Whole
    };
    draw_list(world, second, 2);
    let (frame, snapshot, _) = frame_snapshot(world, plan, layers);
    let work = FrameWork {
        snapshot: &snapshot,
        ui: Some(&frame),
        batch,
    };
    let outcome = host.flush_work(work, &frame.assets(&meshes)).unwrap();
    assert!(
        outcome.report.failures.is_empty(),
        "{:?}",
        outcome.report.examples
    );
    assert_eq!(outcome.report.built_by_kind["DrawMesh"], 2);
    read_atlas(host, &frame, snapshot, &meshes)
}

pub(in super::super) fn translucent_shader() -> SyntheticShader {
    let mut shader = no_cull(synthetic_shader(&[], &[pass("fs_tint")]));
    let blend = &mut shader.shader.parsed.sub_shaders[0].passes[0].state.blend[0];
    blend.src = fixed(5.0);
    blend.dst = fixed(10.0);
    shader
}
