use super::group_behavior::group;
use super::groups::group_program;
use super::*;
use crate::object::{GameCullMode, Winding};

const FRONT: [u8; 4] = [255, 0, 0, 255];
const BACK: [u8; 4] = [0, 0, 255, 255];

const FACING_WGSL: &str = r"
@vertex fn vs_group(
    @location(0) position: vec3<f32>,
    @location(2) scale: vec4<f32>,
    @location(3) offset: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    return vec4<f32>(position * scale.xyz + offset.xyz, 1.0);
}
@fragment fn fs_group(@builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    return select(vec4<f32>(0.0, 0.0, 1.0, 1.0), vec4<f32>(1.0, 0.0, 0.0, 1.0), is_front);
}
";

fn facing_program(cull: GameCullMode) -> crate::object::GameMaterialProgram {
    let source = StageSource::Wgsl(Arc::from(FACING_WGSL));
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
    program.with_gbuffer_cull(cull)
}

fn facing_group(
    id: u64,
    x: f32,
    reverse_face: bool,
    winding: Winding,
) -> crate::object::InstanceGroup {
    let bounds = [glam::Vec3::splat(-1.0), glam::Vec3::splat(1.0)];
    let sign = if reverse_face { -1.0 } else { 1.0 };
    let mut instance = group(id, [sign, 1.0, 1.0, 1.0], x, bounds);
    instance.draw.winding = winding;
    instance
}

struct FaceSamples {
    left: [u8; 4],
    middle: [u8; 4],
    right: [u8; 4],
    draws: usize,
}

fn facing_pixels(group_draws: &[(f32, bool, Winding)], cull: GameCullMode) -> FaceSamples {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut programs = GameMaterialPrograms::default();
    programs.register(facing_program(cull));
    for (index, &(x, reverse_face, winding)) in group_draws.iter().enumerate() {
        programs
            .register_group(facing_group(index as u64 + 1, x, reverse_face, winding))
            .unwrap();
    }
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
    let row = texture.height() as usize / 2 * width;
    FaceSamples {
        left: pixels[row + width / 5],
        middle: pixels[row + width / 2],
        right: pixels[row + 4 * width / 5],
        draws,
    }
}

#[test]
fn ordinary_group_uses_back_culling_for_front_and_reversed_faces() {
    let front = facing_pixels(&[(0.0, false, Winding::Ordinary)], GameCullMode::Back);
    let reversed = facing_pixels(&[(0.0, true, Winding::Ordinary)], GameCullMode::Back);
    assert_eq!(front.middle, FRONT);
    assert_ne!(reversed.middle, FRONT);
    assert_ne!(reversed.middle, BACK);
    assert_eq!(front.draws, 1);
    // The GPU culls the reversed face after the draw has been recorded.
    assert_eq!(reversed.draws, 1);
}

#[test]
fn two_sided_group_shades_each_orientation_in_one_draw() {
    let front = facing_pixels(&[(0.0, false, Winding::TwoSided)], GameCullMode::Back);
    let back = facing_pixels(&[(0.0, true, Winding::TwoSided)], GameCullMode::Back);
    assert_eq!(front.middle, FRONT);
    assert_eq!(back.middle, BACK);
    assert_eq!(front.draws, 1);
    assert_eq!(back.draws, 1);
}

#[test]
fn two_sided_group_with_culling_already_disabled_draws_only_once() {
    let back = facing_pixels(&[(0.0, true, Winding::TwoSided)], GameCullMode::None);
    assert_eq!(back.draws, 1);
    assert_eq!(back.middle, BACK);
}

#[test]
fn adjacent_winding_modes_restore_pipeline_and_binding_state() {
    for reverse_last in [false, true] {
        let result = facing_pixels(
            &[
                (-0.6, false, Winding::Ordinary),
                (0.0, true, Winding::TwoSided),
                (0.6, reverse_last, Winding::Ordinary),
            ],
            GameCullMode::Back,
        );
        assert_eq!(result.left, FRONT);
        assert_eq!(result.middle, BACK);
        if reverse_last {
            assert_ne!(result.right, BACK, "ordinary back culling was not restored");
            assert_ne!(result.right, FRONT);
        } else {
            assert_eq!(result.right, FRONT);
        }
        assert_eq!(result.draws, 3);
    }
}
