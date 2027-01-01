#[test]
fn mirrored_group_pipeline_records_its_declared_triangle() {
    use crate::object::{GameCullMode, Winding};

    let mut programs = GameMaterialPrograms::default();
    programs.register(group_program().with_gbuffer_cull(GameCullMode::None));
    let mut mirrored = group(
        22,
        [0.8, 0.4, 0.2, 1.0],
        0.0,
        [glam::Vec3::splat(-0.3), glam::Vec3::splat(0.3)],
    );
    mirrored.draw.winding = Winding::Mirrored;
    programs.register_group(mirrored).unwrap();

    assert!(
        rendered_group_pixels(&programs).contains(&[204, 102, 51, 255]),
        "mirrored front-face pipeline preserves the declared group draw"
    );
}

#[test]
fn group_draw_declares_ordinary_mirrored_or_two_sided_winding() {
    use crate::object::Winding;

    let ordinary = group(1, [1.0; 4], 0.0, [glam::Vec3::ZERO, glam::Vec3::ONE]);
    assert_eq!(ordinary.draw.winding, Winding::Ordinary);
    let mirrored = GroupDraw {
        winding: Winding::Mirrored,
        ..ordinary.draw.clone()
    };
    let two_sided = GroupDraw {
        winding: Winding::TwoSided,
        ..ordinary.draw
    };
    assert_eq!(mirrored.winding, Winding::Mirrored);
    assert_eq!(two_sided.winding, Winding::TwoSided);
}

use super::groups::{group_program, registered_group_program};
use super::*;
use crate::object::{GroupDraw, InstanceGroup};

pub(super) fn group(
    id: u64,
    colour: [f32; 4],
    offset: f32,
    bounds: [glam::Vec3; 2],
) -> InstanceGroup {
    let records = colour
        .into_iter()
        .chain([offset, 0.0, 0.0, 0.0])
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    InstanceGroup {
        id,
        format: 0,
        choice: 0,
        bounds,
        count: 1,
        data: crate::object::GroupData::Records(records.into()),
        draw: GroupDraw {
            material: 1,
            mesh: 1,
            level: 0,
            indices: 0..6,
            winding: crate::object::Winding::Ordinary,
        },
    }
}

fn rendered_group_pixels(programs: &GameMaterialPrograms) -> Vec<[u8; 4]> {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    read_rgba8(&context, &texture)
}

fn rendered_center_pixel(scene: &RenderScene, programs: &GameMaterialPrograms) -> [u8; 4] {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let pixels = read_rgba8(&context, &texture);
    let center =
        texture.height() as usize / 2 * texture.width() as usize + texture.width() as usize / 2;
    pixels[center]
}

fn rendered_declared_draw_count(scene: &RenderScene, programs: &GameMaterialPrograms) -> usize {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let _ = crate::draw::SceneGpu::take_declared_draw_count_for_test();
    frame(&mut renderer, &context);
    crate::draw::SceneGpu::take_declared_draw_count_for_test()
}

/// The group program drawn through the camera, as the declared object is, so that a group on the
/// object ties with it in depth and the draw order decides the pixel.
fn camera_group_program() -> crate::object::GameMaterialProgram {
    let source = StageSource::Wgsl(Arc::from(
        "struct Frame { view_projection: mat4x4<f32> }
@group(0) @binding(0) var<uniform> frame: Frame;
struct Output { @builtin(position) position: vec4<f32>, @location(0) colour: vec4<f32> }
@vertex fn vs_group(@location(0) position: vec3<f32>, @location(2) colour: vec4<f32>, @location(3) offset: vec4<f32>) -> Output {
    var output: Output;
    output.position = frame.view_projection * vec4<f32>(position + offset.xyz, 1.0);
    output.colour = colour;
    return output;
}
@fragment fn fs_group(input: Output) -> @location(0) vec4<f32> { return input.colour; }",
    ));
    let mut program = group_program();
    program.stages = GameStageSources::new(
        StageModule {
            source: source.clone(),
            entry_point: "vs_group".into(),
            kind: StageKind::Vertex,
        },
        StageModule {
            source,
            entry_point: "fs_group".into(),
            kind: StageKind::Fragment,
        },
        None,
    );
    program
}

/// Two ordinary declared objects: one 0.2 m right of the origin, and one 0.9 m left of it, which
/// no group reaches.
fn overlapping_declared_scene() -> RenderScene {
    let source = super::super::declared_casters::declared_scene_with_engine_stream_placement();
    let objects = vec![
        super::super::fixture::object([0, 0, 0], 0, 0),
        super::super::fixture::object([200, 0, 0], 1, 1),
        super::super::fixture::object([-900, 0, 0], 1, 1),
    ];
    let geometry = SceneGeometry::new(source.geometry().meshes().to_vec(), objects)
        .and_then(|geometry| {
            geometry.with_declared_formats(vec![
                super::super::declared_casters::position_format(),
                super::super::declared_casters::position_format(),
            ])
        })
        .unwrap();
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

#[test]
fn registered_groups_draw_after_declared_objects_in_registration_order() {
    // The groups repeat the right-hand object vertex for vertex.
    let bounds = [
        glam::Vec3::new(-0.1, -0.3, -0.3),
        glam::Vec3::new(0.5, 0.3, 0.3),
    ];
    let scene = overlapping_declared_scene();
    let mut without_groups = GameMaterialPrograms::default();
    without_groups.register(super::super::declared_casters::game_program(1));
    assert_eq!(
        rendered_center_pixel(&scene, &without_groups),
        ALBEDO,
        "without groups the declared object owns the center pixel"
    );
    let baseline_draws = rendered_declared_draw_count(&scene, &without_groups);
    let mut programs = GameMaterialPrograms::default();
    programs.register(camera_group_program());
    programs.register(super::super::declared_casters::game_program(1));
    let mut first = group(17, [0.8, 0.4, 0.2, 1.0], 0.2, bounds);
    first.draw.mesh = 2;
    let mut last = group(18, [0.4, 0.8, 0.2, 1.0], 0.2, bounds);
    last.draw.mesh = 2;
    programs.register_group(first).unwrap();
    programs.register_group(last).unwrap();

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let _ = crate::draw::SceneGpu::take_declared_draw_count_for_test();
    frame(&mut renderer, &context);
    let draws = crate::draw::SceneGpu::take_declared_draw_count_for_test();
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let pixels = read_rgba8(&context, &texture);
    let width = texture.width() as usize;
    let center = (texture.height() as usize / 2) * width + width / 2;
    assert_eq!(
        pixels[center],
        [102, 204, 51, 255],
        "last registered group wins at center"
    );
    let object_only = (texture.height() as usize / 2) * width + width / 2 - 24;
    assert_eq!(
        pixels[object_only], ALBEDO,
        "declared object keeps its pixel outside both groups"
    );
    assert_eq!(
        draws - baseline_draws,
        2,
        "the two groups add exactly two declared draws"
    );
}

#[test]
fn group_bounds_control_visibility() {
    let visible = [glam::Vec3::splat(-0.3), glam::Vec3::splat(0.3)];
    let off_view = [glam::Vec3::splat(20.0), glam::Vec3::splat(21.0)];
    let make_programs = |bounds| {
        let mut programs = GameMaterialPrograms::default();
        programs.register(group_program());
        programs
            .register_group(group(17, [0.8, 0.4, 0.2, 1.0], 0.0, bounds))
            .unwrap();
        programs
    };
    let hidden_programs = make_programs(off_view);
    let shown_programs = make_programs(visible);
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let hidden = rendered_group_pixels(&hidden_programs);
    let shown = rendered_group_pixels(&shown_programs);
    assert!(
        !hidden.contains(&[204, 102, 51, 255]),
        "off-view bounds leave no group pixels"
    );
    assert!(
        shown.contains(&[204, 102, 51, 255]),
        "in-view bounds show the group"
    );
    assert_eq!(
        rendered_declared_draw_count(&scene, &hidden_programs),
        0,
        "off-view bounds record no group draw"
    );
    assert_eq!(
        rendered_declared_draw_count(&scene, &shown_programs),
        1,
        "in-view bounds record one group draw"
    );
}

#[test]
fn records_program_without_set_three_draws_without_instance_binding() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    assert!(
        read_rgba8(&context, &texture).contains(&[204, 102, 51, 255]),
        "record-backed group draws without set three"
    );
    assert!(
        context
            .submission()
            .census()
            .snapshot()
            .owners()
            .iter()
            .all(|(owner, _)| owner != "declared instance data"),
        "records-only programs do not allocate declared instance data"
    );
}

#[test]
fn engine_program_without_set_three_draws_declared_geometry() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_with_engine_stream_placement();
    let source = StageSource::Wgsl(Arc::from(
        "struct Output { @builtin(position) position: vec4<f32> }
@vertex fn vs_game(@builtin(vertex_index) vertex: u32) -> Output { let points = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0)); var output: Output; output.position = vec4<f32>(points[vertex % 3u], 0.0, 1.0); return output; }
@fragment fn fs_game() -> @location(0) vec4<f32> { return vec4<f32>(0.25, 0.6, 0.75, 1.0); }",
    ));
    let stages = GameStageSources::new(
        StageModule {
            source: source.clone(),
            entry_point: "vs_game".into(),
            kind: StageKind::Vertex,
        },
        StageModule {
            source,
            entry_point: "fs_game".into(),
            kind: StageKind::Fragment,
        },
        None,
    );
    let mut programs = GameMaterialPrograms::default();
    programs.register(crate::object::GameMaterialProgram::new(1, stages));
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    frame(&mut renderer, &context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    assert!(
        read_rgba8(&context, &texture).contains(&[64, 153, 191, 255]),
        "Engine stream geometry draws without set three"
    );
    assert!(
        context
            .submission()
            .census()
            .snapshot()
            .owners()
            .iter()
            .all(|(owner, _)| { owner != "declared instance data" }),
        "programs without set three do not allocate declared instance data"
    );
}

#[test]
fn retained_declared_route_draws_registered_groups_in_new_generation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut previous = shadowed(&context, &scene, settings()).unwrap();
    previous
        .scene_mut()
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    previous.scene_mut().set_deferred_route(Some(route()));
    frame(&mut previous, &context);
    let old_texture = previous.scene_mut().gbuffer_texture(0).unwrap();
    let old_pixels = read_rgba8(&context, &old_texture);
    assert!(
        old_pixels.contains(&[204, 102, 51, 255]),
        "previous generation draws its registered group"
    );

    let mut next = shadowed(&context, &scene, settings()).unwrap();
    next.scene_mut()
        .retain_declared_route_from(previous.scene_mut())
        .unwrap();
    frame(&mut next, &context);
    let new_texture = next.scene_mut().gbuffer_texture(0).unwrap();
    let new_pixels = read_rgba8(&context, &new_texture);
    assert!(
        new_pixels.contains(&[204, 102, 51, 255]),
        "retained generation draws the registered group's colour"
    );
    assert_eq!(
        new_pixels, old_pixels,
        "retained group pixels match the previous generation"
    );
}

fn shadow_scene(with_caster: bool) -> RenderScene {
    let source = super::super::declared_casters::declared_scene_with_engine_stream_placement();
    let mut objects = vec![super::super::fixture::object([0, 0, 0], 0, 0)];
    if with_caster {
        objects.push(super::super::fixture::object([0, 0, 1_000], 1, 1).with_shadow_only(true));
    }
    let geometry = SceneGeometry::new(source.geometry().meshes().to_vec(), objects)
        .and_then(|geometry| {
            geometry.with_declared_formats(vec![
                super::super::declared_casters::position_format(),
                super::super::declared_casters::position_format(),
            ])
        })
        .unwrap();
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

fn shadow_programs() -> GameMaterialPrograms {
    let mut programs = GameMaterialPrograms::default();
    programs.register(group_program());
    programs.register(super::super::declared_casters::game_program(1));
    for (id, colour) in [(17, [0.8, 0.4, 0.2, 1.0]), (18, [0.4, 0.8, 0.2, 1.0])] {
        let bounds = [glam::Vec3::splat(-0.3), glam::Vec3::splat(0.3)];
        let mut instance_group = group(id, colour, 0.0, bounds);
        instance_group.draw.mesh = 2;
        programs.register_group(instance_group).unwrap();
    }
    programs
}

fn shadow_frame(with_caster: bool) -> (Vec<Vec<f32>>, Vec<[u8; 4]>) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = shadow_scene(with_caster);
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&shadow_programs())
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    let pixels = read_rgba8(&context, &texture);
    let depth = super::super::refresh::depth_layers(&context, &renderer);
    (depth, pixels)
}

#[test]
fn shadow_only_placement_casts_while_the_camera_draws_only_the_group() {
    let (without, control_pixels) = shadow_frame(false);
    let (with, shadow_only_pixels) = shadow_frame(true);
    let layer_without = without.first().expect("shadow cascade exists");
    let layer_with = with.first().expect("shadow cascade exists");
    assert_eq!(layer_without.len(), 512 * 512, "cascade layer size");
    assert_eq!(layer_with.len(), 512 * 512, "cascade layer size");
    let texel = 237 * 512 + 256;
    let (bare, cast) = (layer_without[texel], layer_with[texel]);
    assert!(
        (cast - bare).abs() > 1e-4,
        "shadow-only caster changes texel (256, 237): without it {bare}, with it {cast}"
    );
    assert!(
        !shadow_only_pixels.contains(&ALBEDO),
        "shadow-only placement has no camera colour"
    );
    assert!(
        control_pixels.contains(&[102, 204, 51, 255])
            && shadow_only_pixels.contains(&[102, 204, 51, 255]),
        "camera G-buffer keeps the registered group colour"
    );
    assert_eq!(
        shadow_only_pixels, control_pixels,
        "shadow-only draw does not change camera pixels"
    );
}

#[test]
fn replacing_programs_releases_group_records_after_frame_resolution() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let _ = crate::draw::SceneGpu::take_declared_draw_count_for_test();
    frame(&mut renderer, &context);
    assert_eq!(
        crate::draw::SceneGpu::take_declared_draw_count_for_test(),
        1,
        "the held frame records its registered group"
    );
    context.submission().wait_submitted().unwrap();
    let held = worldrunner_render_gpu::test_support::HeldPoller::start(context.device());
    let census = context.submission().census();
    let group_bytes = || {
        census
            .snapshot()
            .owners()
            .iter()
            .find(|(owner, _)| *owner == "declared instance group records")
            .map_or(0, |(_, bytes)| *bytes)
    };
    assert_eq!(group_bytes(), 64, "two records at stride 32 are counted");
    renderer
        .scene_mut()
        .set_game_material_programs(&GameMaterialPrograms::default())
        .unwrap();
    assert_eq!(group_bytes(), 64, "unresolved frame retains group records");
    held.release_after(std::time::Duration::from_millis(10))
        .join()
        .unwrap();
    held.join();
    assert_eq!(
        group_bytes(),
        0,
        "resolved frame releases old group records"
    );
}

fn uniform_group_shadow_frame(with_caster: bool) -> (Vec<Vec<f32>>, Vec<[u8; 4]>) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = shadow_scene(with_caster);
    let mut programs = super::uniform_groups::registrations();
    programs.register(super::super::declared_casters::game_program(1));
    let mut group = super::uniform_groups::group(31, 0, 0.0, [0.0, 1.0, 0.0, 1.0]);
    group.draw.mesh = 2;
    let source = Arc::new(super::uniform_groups::Selected(Arc::new(
        parking_lot::Mutex::new(crate::draw::DeclaredFrame {
            groups: vec![group],
            constants: Vec::new(),
        }),
    )));
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    (
        super::super::refresh::depth_layers(&context, &renderer),
        read_rgba8(&context, &texture),
    )
}

#[test]
fn stock_shadow_caster_and_selected_uniform_gbuffer_group_draw_in_one_frame() {
    let (control_depth, control_pixels) = uniform_group_shadow_frame(false);
    let (caster_depth, caster_pixels) = uniform_group_shadow_frame(true);
    let control = control_depth.first().expect("cascade depth is resident");
    let caster = caster_depth.first().expect("cascade depth is resident");
    assert!(
        control
            .iter()
            .zip(caster)
            .any(|(a, b)| (a - b).abs() > 1e-4),
        "stock caster changes shadow depth"
    );
    assert!(
        control_pixels.contains(&[0, 255, 0, 255]),
        "selected uniform group draws in the G-buffer"
    );
    assert_eq!(
        caster_pixels, control_pixels,
        "shadow-only caster has no camera draw"
    );
}
