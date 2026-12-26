//! Registered groups drawn by a route that shares the frame's prepass depth.
use super::super::deferred_depth_pixels::{Members, make_renderer, mixed_scene_at};
use super::super::deferred_gbuffer::groups::registered_group_program;
use super::super::deferred_gbuffer::{read_rgba8, route};
use super::super::impostor::camera;
use super::super::*;
use crate::compositor::{ColorDepth, FrameRenderer};
use crate::renderer::depth::DepthMode;
use worldrunner_render_post::{AttachmentView, ResourceRef};

const RED: [u8; 4] = [204, 102, 51, 255];
const GREEN: [u8; 4] = [102, 204, 51, 255];

#[test]
fn frame_depth_draws_registered_groups_on_depth_only_format() {
    let _session = crate::test_support::SceneTestSession::acquire();
    assert_groups_draw(&context(), DepthMode::Independent);
}

#[test]
fn frame_depth_draws_registered_groups_on_combined_format() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::DEPTH32FLOAT_STENCIL8)
        .expect("combined frame depth requires DEPTH32FLOAT_STENCIL8");
    assert_groups_draw(&context, DepthMode::Prepass);
}

/// The scene has no stock geometry, so nothing in the prepass depth can hide the groups.
fn assert_groups_draw(context: &GpuContext, mode: DepthMode) {
    let scene = mixed_scene_at(Members::BACKGROUND, [-457, 0, 2000]);
    let view = camera();
    let mut renderer = make_renderer(context, &scene);
    renderer.set_depth_fitting(context, None).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_frame_depth()));
    let mut frame = FrameRenderer::hdr(
        context,
        [view.viewport().width, view.viewport().height],
        crate::offscreen::OffscreenTarget::COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap();
    if mode == DepthMode::Independent {
        // The test device always has the combined format when the adapter offers it.
        frame.independent_depth_for_test(context.device());
    }
    renderer.scene_mut().register_deferred_route(&mut frame);
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        frame.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        frame.targets().depth().texture(),
    )
    .unwrap();
    let attachments = ColorDepth {
        color: &color,
        depth: &depth,
    };
    super::super::render_views(&mut renderer, &mut frame, context, &view, attachments).unwrap();
    assert_eq!(frame.ssao.as_ref().unwrap().depth.format(), mode.format());
    assert_eq!(
        renderer.scene_mut().declared_gbuffer_depth_modes_for_test(),
        std::collections::BTreeSet::from([mode]),
        "the groups are prepared only for the depth they draw into"
    );
    assert_group_pixels(context, &renderer.scene_mut().gbuffer_texture(0).unwrap());
}

fn assert_group_pixels(context: &GpuContext, texture: &wgpu::Texture) {
    let width = texture.width() as usize;
    let pixels = read_rgba8(context, texture);
    let column = |wanted: [u8; 4]| {
        pixels
            .iter()
            .position(|pixel| *pixel == wanted)
            .map(|index| index % width)
    };
    let red = column(RED).expect("the red group instance is in the shared G-buffer");
    let green = column(GREEN).expect("the green group instance is in the shared G-buffer");
    assert!(red < width / 2, "the red instance is on the left: x={red}");
    assert!(
        green > width / 2,
        "the green instance is on the right: x={green}"
    );
}
