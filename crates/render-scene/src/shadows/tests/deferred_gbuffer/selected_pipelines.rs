//! A route with a group source prepares the pipelines of every registered choice when it first uses
//! a G-buffer context, so a group that comes into view later builds none.
use super::declared_casters::declared_scene_without_declared_placements;
use super::selected_constants::{ConstantsSource, draw_halves};
use super::uniform_groups::{BLUE, RED, group, program, registrations, textured_records_program};
use super::*;
use crate::draw::{DeclaredFrame, SceneGpu};
use crate::object::{GameCullMode, GameMaterialPrograms, GroupData, InstanceGroup, Winding};
use std::collections::BTreeSet;
use std::sync::Arc;
use worldrunner_render_program::runtime::RuntimeStats;

pub(super) fn selection(groups: Vec<InstanceGroup>) -> DeclaredFrame {
    DeclaredFrame {
        groups,
        constants: Vec::new(),
    }
}

/// A group that choice 0 of `registrations` draws red and choice 1 draws green.
pub(super) fn chosen(id: u64, choice: u16, offset: f32) -> InstanceGroup {
    group(id, choice, offset, [1.0, 0.0, 0.0, 1.0])
}

pub(super) fn left(colour: [u8; 4]) -> [BTreeSet<[u8; 4]>; 2] {
    [[colour].into(), BTreeSet::new()]
}

pub(super) fn stats(renderer: &ShadowedScene) -> RuntimeStats {
    renderer.pipelines.object_runtime_stats()
}

/// The counters an unchanged frame must leave alone.
pub(super) fn preparation(stats: RuntimeStats) -> [u64; 3] {
    [
        stats.pipelines_built,
        stats.pipeline_keys_computed,
        stats.sets_prepared,
    ]
}

pub(super) fn source_renderer(
    context: &GpuContext,
    scene: &RenderScene,
    programs: &GameMaterialPrograms,
    source: Arc<ConstantsSource>,
) -> ShadowedScene {
    let mut renderer = shadowed(context, scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(programs)
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    renderer
}

fn culled(cull: GameCullMode) -> GameMaterialPrograms {
    let mut programs = GameMaterialPrograms::default();
    programs.register(program(0).with_gbuffer_cull(cull));
    programs
}

/// The uniform-group scene with one more opaque material for each entry of `double_sided`, from
/// material 2 on.
fn scene_with_materials(double_sided: &[bool]) -> RenderScene {
    let source = declared_scene_without_declared_placements();
    let mut materials = source.resources().materials().to_vec();
    materials.extend(double_sided.iter().map(|&double_sided| {
        SceneMaterial::new(SceneMaterialParts {
            albedo: TextureHandle::from_raw(0),
            normal: None,
            roughness_metallic: None,
            ambient_occlusion: None,
            self_illumination: None,
            roughness_micro: 1_000_000,
            metalness_micro: 0,
            alpha_mode: SceneAlphaMode::Opaque,
            double_sided,
        })
        .unwrap()
    }));
    RenderScene::new(SceneParts {
        resources: SceneResources::new(source.resources().textures().to_vec(), materials).unwrap(),
        geometry: source.geometry().clone(),
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

/// What the first frame after an install of `programs` adds to the counters, with nothing
/// selected. The frame after it must add nothing.
fn prepared_by_install(scene: &RenderScene, programs: &GameMaterialPrograms) -> [u64; 3] {
    let context = context();
    let source = ConstantsSource::new(selection(Vec::new()));
    let none = GameMaterialPrograms::default();
    let mut renderer = source_renderer(&context, scene, &none, source);
    frame(&mut renderer, &context);
    let before = preparation(stats(&renderer));
    renderer
        .scene_mut()
        .set_game_material_programs(programs)
        .unwrap();
    frame(&mut renderer, &context);
    let after = preparation(stats(&renderer));
    frame(&mut renderer, &context);
    assert_eq!(preparation(stats(&renderer)), after, "prepared once");
    std::array::from_fn(|index| after[index] - before[index])
}

#[test]
fn an_install_prepares_each_distinct_state_of_every_choice_once() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let scene = declared_scene_without_declared_placements();
    for (programs, expected, case) in [
        (
            culled(GameCullMode::Back),
            3,
            "one choice, back faces culled",
        ),
        (
            culled(GameCullMode::None),
            2,
            "two-sided and ordinary share a pipeline without culling",
        ),
        (registrations(), 6, "two choices of a one-sided material"),
    ] {
        let [built, ..] = prepared_by_install(&scene, &programs);
        assert_eq!(built, expected, "{case}");
    }
}

#[test]
fn a_winding_first_drawn_later_builds_no_pipeline() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = ConstantsSource::new(selection(vec![chosen(801, 0, -0.45)]));
    let mut renderer = source_renderer(
        &context,
        &declared_scene_without_declared_placements(),
        &culled(GameCullMode::Back),
        source.clone(),
    );
    assert_eq!(draw_halves(&mut renderer, &context), left(RED));
    let built = stats(&renderer).pipelines_built;
    for (winding, drawn) in [
        (Winding::Mirrored, [BTreeSet::new(), BTreeSet::new()]),
        (Winding::TwoSided, left(RED)),
    ] {
        let mut turned = chosen(801, 0, -0.45);
        turned.draw.winding = winding;
        source.set(selection(vec![turned]));
        let _ = SceneGpu::take_declared_draw_count_for_test();
        assert_eq!(draw_halves(&mut renderer, &context), drawn, "{winding:?}");
        assert_eq!(
            SceneGpu::take_declared_draw_count_for_test(),
            1,
            "{winding:?}"
        );
        assert_eq!(stats(&renderer).pipelines_built, built, "{winding:?}");
    }
}

/// Draws material 1, then material 2 in every winding, which must build nothing. Returns what the
/// ordinary winding of material 2 drew.
fn second_material(programs: &GameMaterialPrograms, double_sided: bool) -> [BTreeSet<[u8; 4]>; 2] {
    let context = context();
    let source = ConstantsSource::new(selection(vec![chosen(802, 0, -0.45)]));
    let scene = scene_with_materials(&[double_sided]);
    let mut renderer = source_renderer(&context, &scene, programs, source.clone());
    assert_eq!(draw_halves(&mut renderer, &context), left(RED));
    let built = stats(&renderer).pipelines_built;
    let [ordinary, _, _] =
        [Winding::Ordinary, Winding::Mirrored, Winding::TwoSided].map(|winding| {
            let mut group = chosen(803, 0, -0.45);
            group.draw.material = 2;
            group.draw.winding = winding;
            source.set(selection(vec![group]));
            let drawn = draw_halves(&mut renderer, &context);
            assert_eq!(stats(&renderer).pipelines_built, built, "{winding:?}");
            drawn
        });
    ordinary
}

#[test]
fn a_double_sided_material_first_drawn_later_builds_no_pipeline() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let drawn = second_material(&culled(GameCullMode::Material), true);
    assert_eq!(drawn, left(RED));
}

#[test]
fn a_slot_variant_first_drawn_later_builds_no_pipeline() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let base = program(0);
    let mut stages = base.stages.clone();
    stages.fragment.source = StageSource::Wgsl(Arc::from(
        "@fragment fn fs_selected() -> @location(0) vec4<f32> { return vec4<f32>(0.0, 0.0, 1.0, 1.0); }",
    ));
    let mut programs = GameMaterialPrograms::default();
    programs.register(base.with_slot_variant(2, stages));
    assert_eq!(second_material(&programs, false), left(BLUE));
}

#[test]
fn preparing_a_choice_makes_no_set_for_each_of_its_materials() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let scene = scene_with_materials(&[false, false]);
    let mut textured = textured_records_program();
    let imports = textured.imports[&1].clone();
    for material in [2, 3] {
        textured = textured.with_imports(material, imports.clone());
    }
    let mut programs = GameMaterialPrograms::default();
    programs.register(textured);
    let [built, _, sets] = prepared_by_install(&scene, &programs);
    assert!(built > 0, "the choice is prepared before it is selected");
    assert!(sets <= 1, "{sets} sets for three materials of one state");

    // A material whose set was not made ahead still draws.
    let context = context();
    let records = [0.0_f32, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let mut last = chosen(804, 0, 0.0);
    last.data = GroupData::Records(records.into());
    last.draw.material = 3;
    let source = ConstantsSource::new(selection(vec![last]));
    let mut renderer = source_renderer(&context, &scene, &programs, source);
    let drawn = draw_halves(&mut renderer, &context);
    assert!(drawn.iter().any(|half| !half.is_empty()));
}
