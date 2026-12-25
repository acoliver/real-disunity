use super::declared_casters::{cast, game_program, largest_difference, position_format};
use super::deferred_gbuffer::{self, ALBEDO};
use super::fixture::settings;
use super::*;
use crate::object::{GameCullMode, GameMaterialPrograms};

fn declared_scene_with_winding(back_face: bool) -> RenderScene {
    declared_scene_with_material(back_face, false)
}

fn declared_scene_with_double_sided(double_sided: bool) -> RenderScene {
    declared_scene_with_material(true, double_sided)
}

fn declared_scene_with_material(back_face: bool, double_sided: bool) -> RenderScene {
    let source = super::declared_casters::declared_scene();
    let indices = if back_face {
        vec![0, 2, 1, 0, 3, 2]
    } else {
        vec![0, 1, 2, 0, 2, 3]
    };
    let mesh = declared_quad_with_indices(indices.into());
    let materials = source.resources().materials();
    let material = materials[1];
    let replacement = SceneMaterial::new(SceneMaterialParts {
        albedo: material.albedo(),
        normal: material.normal(),
        roughness_metallic: material.roughness_metallic(),
        ambient_occlusion: material.ambient_occlusion(),
        self_illumination: material.self_illumination(),
        roughness_micro: material.roughness_micro(),
        metalness_micro: material.metalness_micro(),
        alpha_mode: material.alpha_mode(),
        double_sided,
    })
    .unwrap();
    let geometry = SceneGeometry::new(
        vec![super::fixture::quad(3_000), mesh],
        source.geometry().objects().to_vec(),
    )
    .and_then(|geometry| geometry.with_declared_formats(vec![position_format()]))
    .unwrap();
    RenderScene::new(SceneParts {
        resources: SceneResources::new(
            source.resources().textures().to_vec(),
            vec![materials[0], replacement],
        )
        .unwrap(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

fn declared_quad_with_indices(indices: Box<[u32]>) -> SceneMesh {
    let half = 0.3_f32;
    let corners = [
        [-half, -half, 0.0],
        [half, -half, 0.0],
        [half, half, 0.0],
        [-half, half, 0.0],
    ];
    let bytes: Vec<u8> = corners
        .iter()
        .flatten()
        .flat_map(|value: &f32| value.to_le_bytes())
        .collect();
    let lod = SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: bytes.into(),
            unpack: Some([1.0; 4]),
        },
        indices,
        ([-300, -300, 0], [300, 300, 0]),
    );
    SceneMesh::new(vec![lod]).unwrap()
}

fn gbuffer(scene: &RenderScene, cull: Option<GameCullMode>) -> Vec<[u8; 4]> {
    let context = context();
    let mut renderer = shadowed(&context, scene, settings()).unwrap();
    let program = cull.map_or_else(
        || game_program(0),
        |mode| game_program(0).with_gbuffer_cull(mode),
    );
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(deferred_gbuffer::route()));
    deferred_gbuffer::frame(&mut renderer, &context);
    let albedo = renderer
        .scene_mut()
        .gbuffer_texture(0)
        .expect("declared G-buffer route has an albedo target");
    deferred_gbuffer::read_rgba8(&context, &albedo)
}

fn has_declared_gbuffer_pixels(texels: &[[u8; 4]]) -> bool {
    texels.contains(&ALBEDO)
}

#[test]
fn gbuffer_cull_none_draws_back_faces_while_the_caster_still_culls_them() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let back_facing = declared_scene_with_winding(true);
    let default_gbuffer = gbuffer(&back_facing, None);
    let two_sided_gbuffer = gbuffer(&back_facing, Some(GameCullMode::None));
    assert!(
        !has_declared_gbuffer_pixels(&default_gbuffer),
        "material culling leaves the back-facing declared G-buffer quad clear"
    );
    assert!(
        has_declared_gbuffer_pixels(&two_sided_gbuffer),
        "GameCullMode::None draws the back-facing declared G-buffer quad"
    );

    let no_caster = cast(&context(), &declared_scene_with_winding(false), None);
    let back_caster = cast(
        &context(),
        &back_facing,
        Some(programs_with_cull(GameCullMode::None)),
    );
    let back_caster_default = cast(
        &context(),
        &back_facing,
        Some(programs_with_cull(GameCullMode::Material)),
    );
    let facing_caster = cast(
        &context(),
        &declared_scene_with_winding(false),
        Some(programs_with_cull(GameCullMode::None)),
    );
    assert!(
        largest_difference(&no_caster, &back_caster) < 1e-6,
        "GameCullMode::None does not change back-face shadow caster depth"
    );
    assert!(
        largest_difference(&no_caster, &back_caster_default) < 1e-6,
        "GameCullMode::Material does not change back-face shadow caster depth"
    );
    assert!(
        largest_difference(&no_caster, &facing_caster) > 1e-3,
        "a declared quad facing the light writes caster depth"
    );
}

#[test]
fn gbuffer_cull_material_follows_double_sided() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let single_sided = declared_scene_with_double_sided(false);
    let double_sided = declared_scene_with_double_sided(true);
    let single_gbuffer = gbuffer(&single_sided, Some(GameCullMode::Material));
    let double_gbuffer = gbuffer(&double_sided, Some(GameCullMode::Material));
    assert!(
        !has_declared_gbuffer_pixels(&single_gbuffer),
        "single-sided material culls back faces in the G-buffer"
    );
    assert!(
        has_declared_gbuffer_pixels(&double_gbuffer),
        "double-sided material draws back faces in the G-buffer"
    );

    let no_caster = cast(&context(), &single_sided, None);
    let single_caster = cast(
        &context(),
        &single_sided,
        Some(programs_with_cull(GameCullMode::Material)),
    );
    let double_caster = cast(
        &context(),
        &double_sided,
        Some(programs_with_cull(GameCullMode::Material)),
    );
    assert!(
        largest_difference(&no_caster, &single_caster) < 1e-6,
        "single-sided material culls back faces in the caster"
    );
    assert!(
        largest_difference(&no_caster, &double_caster) > 1e-3,
        "double-sided material draws back faces in the caster"
    );
}

fn programs_with_cull(cull: GameCullMode) -> GameMaterialPrograms {
    let program = game_program(0).with_gbuffer_cull(cull);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    programs
}
