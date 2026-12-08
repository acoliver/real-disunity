//! Authored RGB-only draws still cover the player overlay, but preserve real target alpha.

use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_plan::simulation::SpriteTextures;
use worldrunner_render_scene::device::{DeviceRequest, GpuContext};
use worldrunner_render_scene::draw::SceneGpu;
use worldrunner_render_scene::frame::FrameUniform;
use worldrunner_render_scene::offscreen::OffscreenTarget;
use worldrunner_render_scene::renderer::{ScenePipelineOptions, ScenePipelines};
use worldrunner_render_scene::simulation::UiOverlay;
use worldrunner_render_scene::{CameraPose, SceneView, Viewport};
use worldrunner_scene_viewer::RetainedUpdate;
use worldrunner_world_simulation::graphics::{MaterialEdit, PropertyValue};

use crate::player_textures::PlayerTextures;
use crate::player_ui::{PlayerUi, Screen};

use super::super::super::gpu::on_device;
use super::super::{SyntheticShader, flush, host_over, material as shader_material};
use super::{
    BLUE, FrameWork, MESH, Mat4, PlayerKernels, RED, SIDE, UiPresentation, World, draw, draw_mesh,
    flat, identity_view, left_half, material, plan, quad, scene, snapshot, stored, world,
};

const RGB: f32 = 14.0;
const RGBA: f32 = 15.0;

pub(in super::super) fn color_mask_shader() -> SyntheticShader {
    let mut shader = super::atlas_blend::translucent_shader();
    let blend = &mut shader.shader.parsed.sub_shaders[0].passes[0].state.blend[0];
    blend.color_mask.property = Some("_ColorMask".into());
    // The same SrcAlpha/OneMinusSrcAlpha pair is authored for RGB and alpha.
    blend.src_alpha = blend.src.clone();
    blend.dst_alpha = blend.dst.clone();
    shader
}

fn masked_material(world: &mut World, mask: f32, alpha: f32) -> super::MaterialId {
    let id = shader_material(world, "ui_color_mask", [1., 0., 0., alpha], [0.; 4]);
    world
        .edit_material(
            id,
            MaterialEdit::Property(PropertyValue::Float("_ColorMask".into(), mask)),
        )
        .unwrap();
    id
}

#[test]
fn rgb_only_child_is_visible_over_default_parent() {
    check_composed_frame(RGB);
}

#[test]
fn rgba_child_remains_visible_over_default_parent() {
    check_composed_frame(RGBA);
}

fn check_composed_frame(mask: f32) {
    let mut world = world();
    let red = masked_material(&mut world, mask, 1.);
    let mut parent = quad(None, None, [0., 0., 8., 8.]);
    parent.color = [0., 0., 1., 1.];
    let mut child = quad(Some(material(&world, red)), None, [2., 2., 4., 4.]);
    child.hierarchy_order = 1;
    let plan = UiPresentation {
        draws: vec![parent, child],
        ..UiPresentation::default()
    };
    let context = pollster::block_on(GpuContext::request(&DeviceRequest::default())).unwrap();
    let (overlay, atlas) = player_layers(&mut world, plan, &context);
    let pixels = compose(&context, &overlay, &atlas);
    for (index, pixel) in pixels.chunks_exact(4).enumerate() {
        let (x, y) = (index % SIDE as usize, index / SIDE as usize);
        let inside = (2..6).contains(&x) && (2..6).contains(&y);
        assert_eq!(
            pixel,
            if inside { RED } else { BLUE },
            "frame pixel ({x}, {y})"
        );
    }
}

fn player_layers(
    world: &mut World,
    plan: UiPresentation,
    context: &GpuContext,
) -> (std::sync::Arc<UiOverlay>, wgpu::Texture) {
    let screen = Screen {
        size: [SIDE; 2],
        max_texture: 64,
    };
    let mut snapshot = snapshot(world);
    snapshot.include_materials(
        world,
        plan.draws
            .iter()
            .filter_map(|draw| draw.material.map(|m| m.id)),
    );
    let mut player = PlayerUi::default();
    let Some(RetainedUpdate::Ui(overlay)) = player
        .update(
            plan,
            screen,
            &SpriteTextures::default(),
            &PlayerTextures::default(),
            |line| panic!("{line}"),
        )
        .unwrap()
    else {
        panic!("expected the player UI update")
    };
    let frame = player.frame().unwrap();
    frame.register(&mut snapshot);
    let directory = tempfile::tempdir().unwrap();
    let gpu = on_device(
        context.device().clone(),
        context.submission().clone(),
        AllocationBudget(64 << 20),
    );
    let mut host = host_over(gpu, PlayerKernels::new(directory.path()));
    let result = host
        .flush_work(
            FrameWork {
                snapshot: &snapshot,
                ui: Some(frame),
                batch: crate::offscreen::UiBatch::Whole,
            },
            &frame.assets(&stored([])),
        )
        .unwrap();
    assert!(
        result.report.failures.is_empty(),
        "{:?}",
        result.report.examples
    );
    assert_eq!(result.report.built_by_kind["DrawMesh"], 1);
    (overlay, host.ui_layers_texture().unwrap())
}

fn compose(
    context: &GpuContext,
    overlay: &std::sync::Arc<UiOverlay>,
    atlas: &wgpu::Texture,
) -> Vec<u8> {
    let viewport = Viewport {
        width: SIDE,
        height: SIDE,
    };
    let view = SceneView::new(
        CameraPose {
            eye_millimeters: [0, -5_000, 0],
            target_millimeters: [0; 3],
        },
        worldrunner_render_plan::SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 100_000,
        },
        viewport,
    )
    .unwrap();
    let device = context.device();
    let authority = context.submission();
    let pipelines = ScenePipelines::new(
        device,
        ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    let mut scene = SceneGpu::empty(device, authority, &pipelines).unwrap();
    scene.set_frame(context.submission(), FrameUniform::unlit(&view));
    scene
        .set_ui_overlay(device, authority, overlay, &[])
        .unwrap();
    scene
        .bind_ui_layers(device, authority, Some(atlas))
        .unwrap();
    OffscreenTarget::new(device, viewport)
        .unwrap()
        .render(context, &mut scene, &pipelines)
        .unwrap()
        .pixels
}

#[test]
fn rgb_only_color_pass_accumulates_fractional_coverage() {
    let mut world = world();
    let blue = flat(&mut world, [0., 0., 1., 1. / 3.]);
    let red = masked_material(&mut world, 8., 0.4);
    let (plan, layers) = plan(
        [blue, red]
            .map(|id| quad(Some(material(&world, id)), None, [2., 2., 4., 4.]))
            .into(),
    );
    let atlas = draw(&mut world, &plan, &layers, &stored([]));
    assert!(
        atlas.outcome.report.failures.is_empty(),
        "{:?}",
        atlas.outcome.report.examples
    );
    // Red uses the authored SrcAlpha blend; blue is masked. Coverage is 0.4 + (1/3)*0.6.
    assert_eq!(atlas.at(1, 1), [170, 0, 255, 153]);
}

#[test]
fn rgb_only_draw_preserves_real_render_texture_alpha() {
    let (mut world, target) = scene();
    identity_view(&mut world);
    let blue = flat(&mut world, [0., 0., 1., 0.25]);
    let red = masked_material(&mut world, RGB, 1.);
    for id in [blue, red] {
        draw_mesh(&mut world, MESH, Mat4::IDENTITY, id, 0, -1);
    }
    let run = flush(&mut world, target, &stored([(MESH, left_half())]));
    assert!(
        run.outcome.report.failures.is_empty(),
        "{:?}",
        run.outcome.report.examples
    );
    assert_eq!(
        run.at(0, 0),
        [255, 0, 0, 64],
        "red draw must not change target alpha"
    );
}
