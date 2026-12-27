//! Group programs share materials with engine foliage without touching its instance data.
use super::*;
use worldrunner_render_plan::{SceneFoliageWindShape, SceneGeometry, SceneParts};

/// The group scene with an engine-format foliage placement of the groups' material.
/// Format 1 has the same layout as the groups' format 0 and no placement.
fn foliage_scene() -> RenderScene {
    let source = declared_casters::declared_scene_without_declared_placements();
    let mut meshes = source.geometry().meshes().to_vec();
    let mesh = u32::try_from(meshes.len()).unwrap();
    meshes.push(fixture::quad(300));
    let mut objects = source.geometry().objects().to_vec();
    objects.push(
        fixture::object([0, 0, 1_000], mesh, 1)
            .with_foliage_wind_shape(SceneFoliageWindShape::new([1700, 650], 2_500_000).unwrap()),
    );
    let format = declared_casters::position_format;
    let geometry = SceneGeometry::new(meshes, objects)
        .and_then(|geometry| geometry.with_declared_formats(vec![format(), format()]))
        .unwrap();
    RenderScene::new(SceneParts {
        resources: source.resources().clone(),
        geometry,
        terrain: None,
        effects: source.effects().cloned(),
    })
    .unwrap()
}

fn foliage_bytes(renderer: &mut ShadowedScene) -> Vec<Vec<u8>> {
    renderer
        .scene_mut()
        .instances
        .batches
        .values()
        .filter(|batch| batch.has_foliage())
        .map(|batch| batch.bytes.clone())
        .collect()
}

#[test]
fn group_programs_register_beside_foliage_and_keep_its_wind() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = foliage_scene();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    let before = foliage_bytes(&mut renderer);
    assert_eq!(before.len(), 1, "one foliage batch");
    let registered = renderer
        .scene_mut()
        .set_game_material_programs(&registrations())
        .map_err(|error| error.to_string());
    assert_eq!(registered, Ok(()));
    assert_eq!(foliage_bytes(&mut renderer), before, "foliage wind bytes");

    let engine = declared_casters::cast(&context, &scene, None);
    let shared = declared_casters::cast(&context, &scene, Some(registrations()));
    assert_eq!(engine, shared, "foliage shadow depth");
}

#[test]
fn a_group_draws_beside_foliage_of_its_material() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let groups = vec![group(301, 0, -0.45, [1.0, 0.0, 0.0, 1.0])];
    let mut renderer = renderer_for_scene(&context, &foliage_scene(), groups);
    assert!(pixels(&mut renderer, &context).contains(&RED));
    assert_eq!(
        renderer.scene_mut().statistics().passes.gbuffer_groups,
        crate::draw::DrawCount {
            calls: 1,
            instances: 1
        }
    );
}

#[test]
fn an_instance_stream_program_is_refused_beside_foliage_and_group_programs() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(&context, &foliage_scene(), settings()).unwrap();
    let before = foliage_bytes(&mut renderer);
    let mut programs = registrations();
    programs.register(declared_casters::game_program(1));
    let error = renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "declared game material programs cannot be registered for a scene with engine foliage"
    );
    assert_eq!(foliage_bytes(&mut renderer), before, "foliage wind bytes");
}
