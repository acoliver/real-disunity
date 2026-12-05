//! The camera-canvas atlas must hold one blend over transparent black on every frame.

use crate::offscreen::{FrameWork, UiBatch, UiProgress};
use worldrunner_world_simulation::{ComponentHandle, World};

use super::super::{
    OffscreenHost, SyntheticShader, fixed, material as shader_material, no_cull, pass,
    synthetic_shader,
};
use super::globals::draw_list;
use super::{
    Camera, CanvasCamera, ComponentDesc, ObjectDesc, PlayerKernels, UiDraw, ZERO, frame_snapshot,
    host, material, plan, quad, read_atlas, scene, set_ui_queue, snapshot, stored,
};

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

fn canvas(world: &mut World, tint: [f32; 4]) -> UiDraw {
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let camera = world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let id = shader_material(world, "translucent", tint, [0.; 4]);
    set_ui_queue(world, id);
    let mut draw = quad(Some(material(world, id)), None, [3., 2., 2., 2.]);
    draw.canvas_camera = Some(CanvasCamera { camera, layer: 0 });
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
