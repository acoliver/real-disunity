//! Renderer list draws use the bound targets, view and rendering layer filters.

use super::*;
use worldrunner_render_program::properties::PropertyValue;
use worldrunner_world_simulation::graphics::{
    PropertyValue as WorldValue, WorldRenderTexture, WorldSampler,
};

#[test]
fn a_draw_carries_the_view_the_script_set_up_and_the_targets_it_bound() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    super::super::support::sun(&mut world, Quat::IDENTITY);
    scene(
        &mut world,
        Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)),
        u32::MAX,
    );
    draw(&mut world, drawing(&[FORWARD]));
    let adapted = run(&mut world, |_| {});
    let listed = lists(&adapted);
    let first = listed[0];
    let values = &first.values.values;
    // The light shines along +Z, so the direction toward it is -Z. It is the host's fallback in
    // the frame's starting globals, below whatever the script sets, and not in the view.
    assert_eq!(
        adapted
            .frame
            .globals
            .values
            .values
            .get("_MainLightPosition"),
        Some(&PropertyValue::Vector([0.0, 0.0, -1.0, 0.0]))
    );
    assert_eq!(values.get("_MainLightPosition"), None);
    // The script's projection is the identity, which has no perspective divide, puts the near
    // plane at 1 and the far plane at -1 and has the half sizes 1. The target is 8 by 8.
    assert_eq!(
        values.get("unity_OrthoParams"),
        Some(&PropertyValue::Vector([1.0, 1.0, 0.0, 1.0]))
    );
    assert_eq!(
        values.get("_ProjectionParams"),
        Some(&PropertyValue::Vector([-1.0, 1.0, -1.0, -1.0]))
    );
    assert_eq!(
        values.get("_ScreenParams"),
        Some(&PropertyValue::Vector([8.0, 8.0, 1.125, 1.125]))
    );
    assert_eq!(
        values.get("unity_MatrixV"),
        Some(&PropertyValue::Matrix([
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 2.0, 3.0, 1.0
        ]))
    );
    // The clip depth takes (w - z) / 2, so the translation's z of 3 becomes -1 and z scales by
    // -1/2. The player's stages negate clip Y, so the matrix negates it first: y scales by -1 and
    // the translation's y of 2 becomes -2.
    assert_eq!(
        values.get("unity_MatrixVP"),
        Some(&PropertyValue::Matrix([
            1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, -0.5, 0.0, 1.0, -2.0, -1.0, 1.0
        ]))
    );
    assert_eq!(
        values.get("_WorldSpaceCameraPos"),
        Some(&PropertyValue::Vector([-1.0, -2.0, -3.0, 0.0]))
    );
    assert!(!first.target.colors.is_empty() && first.target.depth.is_some());
}

#[test]
fn a_view_change_after_the_setup_reaches_the_draw_and_keeps_the_bound_targets() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    world
        .record_offscreen(OffscreenWork::SetViewProjection {
            view: Mat4::from_translation(Vec3::new(4.0, 5.0, 6.0)).to_cols_array(),
            projection: Mat4::IDENTITY.to_cols_array(),
        })
        .unwrap();
    draw(&mut world, drawing(&[FORWARD]));
    let adapted = run(&mut world, |_| {});
    let first = lists(&adapted)[0];
    assert_eq!(
        first.values.values.get("_WorldSpaceCameraPos"),
        Some(&PropertyValue::Vector([-4.0, -5.0, -6.0, 0.0])),
        "the draw sees the view the command buffer set"
    );
    assert!(!first.target.colors.is_empty() && first.target.depth.is_some());
}

#[test]
fn globals_set_before_a_draw_reach_the_draw_through_a_record_in_front_of_it() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    world
        .record_offscreen(OffscreenWork::SetGlobal(WorldValue::Float(
            "_Fade".to_owned(),
            0.5,
        )))
        .unwrap();
    draw(&mut world, drawing(&[FORWARD]));
    let adapted = run(&mut world, |_| {});
    let kinds: Vec<_> = adapted
        .frame
        .records
        .iter()
        .map(|record| match record {
            Record::Globals(_) => "globals",
            Record::Draws(_) => "draws",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        ["other", "globals", "draws"],
        "the camera render, then the draw"
    );
}

#[test]
fn a_draw_with_no_target_bound_or_with_nothing_to_draw_makes_no_record() {
    let mut world = world();
    let [lit, unlit, _] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[unlit], None);
    let object = super::super::support::object(&mut world, 0, Vec3::ZERO, Quat::IDENTITY);
    let camera = world
        .add_component(object, ComponentDesc::Camera(Camera::default()))
        .unwrap();
    let unrelated = render_texture(&mut world, [2, 2]);
    world
        .record_offscreen(OffscreenWork::CameraRender {
            camera,
            target: unrelated,
        })
        .unwrap();
    cull(&mut world, 5, u32::MAX, Vec::new());
    draw(&mut world, drawing(&[FORWARD]));
    let adapted = run(&mut world, |_| {});
    assert_eq!(
        adapted.report.skipped_by_kind["DrawRendererList: UnboundTarget"],
        1
    );
    // With a target bound the list is admitted and empty: the one renderer has no forward pass.
    let mut world = super::super::support::world();
    let [_, unlit, _] = shaders(&mut world);
    let _ = lit;
    placed(&mut world, (0, 0, Vec3::ZERO), &[unlit], None);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    let adapted = run(&mut world, |_| {});
    assert!(lists(&adapted).is_empty());
    assert_eq!(adapted.report.lists.empty, 1);
    assert!(adapted.report.skipped.is_empty());
}

#[test]
fn a_renderer_whose_mesh_the_host_lacks_is_left_out_of_the_list_by_reason() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    placed(&mut world, (1, 0, Vec3::ZERO), &[lit], None);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    let adapted = run(&mut world, |available| {
        available.meshes.remove(&(MESH + 1));
    });
    let listed = lists(&adapted);
    assert_eq!(meshes(&adapted, listed[0]), [(0, 0)]);
    assert_eq!(
        adapted.report.lists.left_out,
        counts(&[("renderer MeshUnavailable", 1)])
    );
    assert_eq!(
        adapted.report.renderers_skipped.values().sum::<usize>(),
        1,
        "counted once, not again by the frame's own pass over the renderers"
    );
}

#[test]
fn a_draw_into_a_camera_with_part_of_its_target_is_skipped_by_reason() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    let target = render_texture(&mut world, [8, 8]);
    let object = super::super::support::object(&mut world, 0, Vec3::ZERO, Quat::IDENTITY);
    let settings = Camera {
        viewport: [0.0, 0.0, 0.5, 1.0],
        ..Camera::default()
    };
    let camera = world
        .add_component(object, ComponentDesc::Camera(settings))
        .unwrap();
    // A camera render names the camera, so the snapshot holds its rectangle.
    let unrelated = render_texture(&mut world, [4, 4]);
    world
        .record_offscreen(OffscreenWork::CameraRender {
            camera,
            target: unrelated,
        })
        .unwrap();
    setup(
        &mut world,
        camera,
        Mat4::IDENTITY,
        TargetRef::Render(target),
    );
    cull(&mut world, 5, u32::MAX, Vec::new());
    draw(&mut world, drawing(&[FORWARD]));
    let adapted = run(&mut world, |_| {});
    assert_eq!(
        adapted.report.skipped_by_kind["DrawRendererList: PartialViewport"],
        1
    );
    assert_eq!(adapted.report.skipped.get(&Skip::PartialViewport), Some(&2));
    assert!(lists(&adapted).is_empty());
}

#[test]
fn a_draw_into_a_mip_has_the_size_of_that_mip() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    let mipped = world
        .create_render_texture(WorldRenderTexture {
            width: 16,
            height: 8,
            format: 8,
            depth_bits: 0,
            depth_stencil_format: 0,
            mip_count: 3,
            srgb: false,
            dimension: 2,
            volume_depth: 1,
            auto_generate_mips: false,
            sampler: WorldSampler::default(),
            generation: 0,
        })
        .unwrap();
    world
        .record_offscreen(OffscreenWork::SetRenderTarget {
            color: vec![TargetRef::Render(mipped)],
            depth: None,
            mip: 2,
            face: -1,
            slice: -1,
        })
        .unwrap();
    draw(&mut world, drawing(&[FORWARD]));
    let adapted = run(&mut world, |_| {});
    assert_eq!(
        lists(&adapted)[0].values.values.get("_ScreenParams"),
        Some(&PropertyValue::Vector([4.0, 2.0, 1.25, 1.5])),
        "level 2 of a 16 by 8 texture is 4 by 2"
    );
}

#[test]
fn a_draw_into_a_depth_target_alone_has_the_size_of_the_depth_target() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed(&mut world, (0, 0, Vec3::ZERO), &[lit], None);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    let depth = render_texture(&mut world, [6, 2]);
    world
        .record_offscreen(OffscreenWork::SetRenderTarget {
            color: Vec::new(),
            depth: Some(TargetRef::Render(depth)),
            mip: 0,
            face: -1,
            slice: -1,
        })
        .unwrap();
    draw(&mut world, drawing(&[FORWARD]));
    let adapted = run(&mut world, |_| {});
    assert_eq!(
        lists(&adapted)[0].values.values.get("_ScreenParams"),
        Some(&PropertyValue::Vector([6.0, 2.0, 1.0 + 1.0 / 6.0, 1.5]))
    );
}

fn rendering_layer_world() -> World {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed_with_rendering_mask(&mut world, (0, 1, Vec3::ZERO), &[lit], None, 0xC);
    placed_with_rendering_mask(&mut world, (1, 1, Vec3::ZERO), &[lit], None, 0x1);
    placed_with_rendering_mask(&mut world, (2, 2, Vec3::ZERO), &[lit], None, 0xC);
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    world
}

fn drawing_with_masks(layer_mask: u32, rendering_layer_mask: u32) -> RendererListDesc {
    let mut desc = drawing(&[FORWARD]);
    if let RendererListDesc::Draw {
        layer_mask: ordinary,
        rendering_layer_mask: rendering,
        ..
    } = &mut desc
    {
        *ordinary = layer_mask;
        *rendering = rendering_layer_mask;
    }
    desc
}

#[test]
fn both_masks_select_only_the_draw_that_matches_both() {
    let mut world = rendering_layer_world();
    draw(&mut world, drawing_with_masks(0x2, 0x6));
    let adapted = run(&mut world, |_| {});
    let listed = lists(&adapted);
    assert_eq!(listed.len(), 1);
    assert_eq!(meshes(&adapted, listed[0]), [(0, 0)]);
}

#[test]
fn the_ordinary_layer_filter_alone_selects_a_and_b() {
    let mut world = rendering_layer_world();
    draw(&mut world, drawing_with_masks(0x2, u32::MAX));
    let adapted = run(&mut world, |_| {});
    assert_eq!(meshes(&adapted, lists(&adapted)[0]), [(0, 0), (1, 0)]);
}

#[test]
fn the_rendering_layer_filter_alone_selects_a_and_c() {
    let mut world = rendering_layer_world();
    draw(&mut world, drawing_with_masks(u32::MAX, 0x6));
    let adapted = run(&mut world, |_| {});
    assert_eq!(meshes(&adapted, lists(&adapted)[0]), [(0, 0), (2, 0)]);
}

#[test]
fn all_bits_in_both_filters_select_all_three_draws() {
    let mut world = rendering_layer_world();
    draw(&mut world, drawing_with_masks(u32::MAX, u32::MAX));
    let adapted = run(&mut world, |_| {});
    assert_eq!(
        meshes(&adapted, lists(&adapted)[0]),
        [(0, 0), (1, 0), (2, 0)]
    );
}

#[test]
fn the_default_renderer_mask_is_selected_by_the_default_all_bits_list() {
    let mut world = world();
    let [lit, ..] = shaders(&mut world);
    placed_with_rendering_mask(
        &mut world,
        (0, 1, Vec3::ZERO),
        &[lit],
        None,
        MeshRenderer::default().rendering_layer_mask,
    );
    scene(&mut world, Mat4::IDENTITY, u32::MAX);
    draw(&mut world, drawing(&[FORWARD]));
    let adapted = run(&mut world, |_| {});
    assert_eq!(meshes(&adapted, lists(&adapted)[0]), [(0, 0)]);
}
