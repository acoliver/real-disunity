//! Retained mesh and placement edits preserve installed group geometry assumptions.
use super::groups::group_program;
use super::*;
use crate::draw::PreparedReplacements;
use crate::object::prepared::GameProgramError;
use crate::object::{GameMaterialInputUpdate, GameMaterialPrograms, GroupDraw, InstanceGroup};
use worldrunner_render_plan::SceneReplacements;
use worldrunner_render_plan::{
    DeclaredFormatId, DeclaredVertices, MeshHandle, SceneGeometry, SceneMesh, SceneMeshLod,
    SceneParts,
};

const GROUP: u64 = 61;

fn mesh_lod(level: u8, format: u16, offset: f32, indices: Vec<u32>) -> SceneMeshLod {
    let vertices = [
        -0.3_f32, -0.3, 0.0, 0.3, -0.3, 0.0, 0.3, 0.3, 0.0, -0.3, 0.3, 0.0,
    ]
    .into_iter()
    .enumerate()
    .map(|(index, value)| {
        if index % 3 == 0 {
            value + offset
        } else {
            value
        }
    })
    .flat_map(f32::to_le_bytes)
    .collect::<Vec<_>>();
    SceneMeshLod::declared(
        level,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(format),
            bytes: vertices.into(),
            unpack: Some([1.0; 4]),
        },
        indices.into(),
        ([-300, -300, 0], [300, 300, 0]),
    )
}

fn group_scene(two_levels: bool) -> RenderScene {
    let source = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut meshes = source.geometry().meshes().to_vec();
    let mut lods = vec![mesh_lod(0, 0, 0.0, vec![0, 1, 2, 0, 2, 3])];
    if two_levels {
        lods.push(mesh_lod(1, 0, 0.0, vec![0, 1, 2, 0, 2, 3]));
    }
    meshes[1] = if two_levels {
        SceneMesh::with_distances(lods, vec![1_000, 2_000]).unwrap()
    } else {
        SceneMesh::new(lods).unwrap()
    };
    meshes.push(SceneMesh::new(vec![mesh_lod(0, 0, 0.0, vec![0, 1, 2, 0, 2, 3])]).unwrap());
    let geometry = SceneGeometry::new(meshes, source.geometry().objects().to_vec())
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

fn registered_programs(level: usize, mesh: usize, format: u16) -> GameMaterialPrograms {
    let mut programs = GameMaterialPrograms::default();
    programs.register(group_program());
    programs
        .register_group(InstanceGroup {
            id: GROUP,
            format,
            choice: 0,
            bounds: [glam::Vec3::splat(-2.0), glam::Vec3::splat(2.0)],
            count: 1,
            data: crate::object::GroupData::Records(
                vec![0.8, 0.4, 0.2, 1.0, -0.55, 0.0, 0.0, 0.0]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>()
                    .into(),
            ),
            draw: GroupDraw {
                material: 1,
                mesh,
                level,
                indices: 0..6,
                winding: crate::object::Winding::Ordinary,
            },
        })
        .unwrap();
    programs
}

fn renderer(context: &GpuContext, scene: &RenderScene, level: usize, mesh: usize) -> ShadowedScene {
    let mut renderer = shadowed(context, scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registered_programs(level, mesh, 0))
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    renderer
}

fn drawn(renderer: &mut ShadowedScene, context: &GpuContext) -> Vec<[u8; 4]> {
    frame(renderer, context);
    let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
    read_rgba8(context, &texture)
}

fn replacement(format: u16, offset: f32, indices: Vec<u32>) -> SceneMesh {
    SceneMesh::new(vec![mesh_lod(0, format, offset, indices)]).unwrap()
}

fn refusal_preserves_group_frame(
    mesh: &SceneMesh,
    level: usize,
    expected: impl FnOnce(&GameProgramError) -> bool,
) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = group_scene(true);
    let mut renderer = renderer(&context, &scene, level, 1);
    let before = drawn(&mut renderer, &context);
    let replacement = PreparedReplacements::new(
        &scene,
        &SceneReplacements {
            textures: Vec::new(),
            meshes: vec![(MeshHandle::from_raw(1), mesh.clone())],
        },
    )
    .unwrap();
    let (gpu, pipelines) = renderer.scene_and_pipelines_mut();
    let result = gpu.replace_resources_prepared(
        context.device(),
        context.submission(),
        pipelines,
        &replacement,
    );
    assert!(
        matches!(result, Err(DrawError::GameProgram(ref error)) if expected(error)),
        "replacement result: {result:?}"
    );
    assert_eq!(
        drawn(&mut renderer, &context),
        before,
        "refusal preserves drawn pixels"
    );
}

#[test]
fn retained_mesh_replacement_with_fewer_levels_is_refused_without_changing_pixels() {
    let original = replacement(0, 0.0, vec![0, 1, 2, 0, 2, 3]);
    refusal_preserves_group_frame(&original, 1, |error| {
        matches!(
            error,
            GameProgramError::GroupLevel {
                group: GROUP,
                mesh: 1,
                level: 1
            }
        )
    });
}

#[test]
fn retained_mesh_replacement_with_another_format_is_refused_without_changing_pixels() {
    let replacement = SceneMesh::with_distances(
        vec![
            mesh_lod(0, 0, 0.0, vec![0, 1, 2, 0, 2, 3]),
            mesh_lod(1, 1, 0.0, vec![0, 1, 2, 0, 2, 3]),
        ],
        vec![1_000, 2_000],
    )
    .unwrap();
    refusal_preserves_group_frame(&replacement, 1, |error| {
        matches!(
            error,
            GameProgramError::GroupLevelFormat {
                group: GROUP,
                format: 0
            }
        )
    });
}

#[test]
fn retained_mesh_replacement_with_a_shorter_index_range_is_refused_without_changing_pixels() {
    let short = SceneMesh::with_distances(
        vec![
            mesh_lod(0, 0, 0.0, vec![0, 1, 2, 0, 2, 3]),
            mesh_lod(1, 0, 0.0, vec![0, 1, 2]),
        ],
        vec![1_000, 2_000],
    )
    .unwrap();
    refusal_preserves_group_frame(&short, 1, |error| {
        matches!(
            error,
            GameProgramError::GroupIndices {
                group: GROUP,
                start: 0,
                end: 6
            }
        )
    });
}

#[test]
fn retained_mesh_replacement_that_fits_changes_group_pixels() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = group_scene(true);
    let mut renderer = renderer(&context, &scene, 1, 1);
    let before = drawn(&mut renderer, &context);
    let mesh = SceneMesh::with_distances(
        vec![
            mesh_lod(0, 0, 0.0, vec![0, 1, 2, 0, 2, 3]),
            mesh_lod(1, 0, 0.25, vec![0, 1, 2, 0, 2, 3]),
        ],
        vec![1_000, 2_000],
    )
    .unwrap();
    let prepared = PreparedReplacements::new(
        &scene,
        &SceneReplacements {
            textures: Vec::new(),
            meshes: vec![(MeshHandle::from_raw(1), mesh)],
        },
    )
    .unwrap();
    let (gpu, pipelines) = renderer.scene_and_pipelines_mut();
    gpu.replace_resources_prepared(context.device(), context.submission(), pipelines, &prepared)
        .unwrap();
    let after = drawn(&mut renderer, &context);
    assert_ne!(
        after, before,
        "accepted replacement changes the group's pixels"
    );
}

#[test]
fn records_replacement_of_a_placed_mesh_is_refused_before_upload() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_with_engine_stream_placement();
    let mut renderer = renderer(&context, &scene, 0, 2);
    let replacement = SceneMesh::new(vec![mesh_lod(0, 0, 0.0, vec![0, 1, 2, 0, 2, 3])]).unwrap();
    let prepared = PreparedReplacements::new(
        &scene,
        &SceneReplacements {
            textures: Vec::new(),
            meshes: vec![(MeshHandle::from_raw(1), replacement)],
        },
    )
    .unwrap();
    let (gpu, pipelines) = renderer.scene_and_pipelines_mut();
    let result = gpu.replace_resources_prepared(
        context.device(),
        context.submission(),
        pipelines,
        &prepared,
    );
    assert!(
        matches!(
            result,
            Err(DrawError::GameProgram(GameProgramError::RecordsPlacement {
                format: 0,
                mesh: 1
            }))
        ),
        "replacement result: {result:?}"
    );
}

#[test]
fn a_new_records_placement_after_program_install_is_refused_without_mutation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = renderer(&context, &scene, 0, 1);
    let before = drawn(&mut renderer, &context);
    let object_count = renderer.scene_mut().instance_handles().count();
    let object = super::super::fixture::object([0, 0, 0], 1, 1);
    let result = renderer.scene_mut().add_instance(object, true);
    assert!(
        matches!(
            result,
            Err(crate::instances::InstanceError::RecordsPlacement { mesh: 1, format: 0 })
        ),
        "placement error names its mesh and format"
    );
    assert_eq!(
        renderer.scene_mut().instance_handles().count(),
        object_count
    );
    assert_eq!(drawn(&mut renderer, &context), before);
}

#[test]
fn retained_select_draw_uses_geometry_refreshed_after_mesh_replacement() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = group_scene(true);
    let mut renderer = renderer(&context, &scene, 0, 2);
    let replacement = replacement(0, 0.0, vec![0, 1, 2]);
    let prepared = PreparedReplacements::new(
        &scene,
        &SceneReplacements {
            textures: Vec::new(),
            meshes: vec![(MeshHandle::from_raw(1), replacement)],
        },
    )
    .unwrap();
    let (gpu, pipelines) = renderer.scene_and_pipelines_mut();
    gpu.replace_resources_prepared(context.device(), context.submission(), pipelines, &prepared)
        .unwrap();
    let result = renderer.scene_mut().update_game_material_inputs(
        0,
        &[GameMaterialInputUpdate::SelectDraw {
            group: GROUP,
            draw: GroupDraw {
                material: 1,
                mesh: 1,
                level: 0,
                indices: 0..6,
                winding: crate::object::Winding::Ordinary,
            },
        }],
    );
    assert!(
        matches!(
            result,
            Err(DrawError::GameProgram(GameProgramError::GroupIndices {
                group: GROUP,
                start: 0,
                end: 6
            }))
        ),
        "stale draw result: {result:?}"
    );
}

#[test]
fn a_vertex_only_program_refuses_a_replacement_that_places_its_format() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_with_engine_stream_placement();
    // Mesh 2 belongs to the group. Mesh 1 is placed and already has an unpack slot.
    let mut group = super::uniform_groups::group(301, 0, 0.0, [1.0, 0.0, 0.0, 1.0]);
    group.draw.mesh = 2;
    let mut renderer = super::uniform_groups::renderer_for_scene(&context, &scene, vec![group]);
    let before = super::uniform_groups::pixels(&mut renderer, &context);
    assert!(
        before.contains(&super::uniform_groups::RED),
        "group colour draws"
    );
    let objects = renderer.scene_mut().instance_handles().count();
    let replacement = PreparedReplacements::new(
        &scene,
        &SceneReplacements {
            textures: Vec::new(),
            meshes: vec![(
                MeshHandle::from_raw(1),
                replacement(0, 0.0, vec![0, 1, 2, 0, 2, 3]),
            )],
        },
    )
    .unwrap();
    let (gpu, pipelines) = renderer.scene_and_pipelines_mut();
    let result = gpu.replace_resources_prepared(
        context.device(),
        context.submission(),
        pipelines,
        &replacement,
    );
    assert!(
        matches!(
            &result,
            Err(crate::draw::DrawError::GameProgram(
                GameProgramError::RecordsPlacement { format: 0, mesh: 1 }
            ))
        ),
        "replacement error: {result:?}"
    );
    assert_eq!(renderer.scene_mut().instance_handles().count(), objects);
    let after = super::uniform_groups::pixels(&mut renderer, &context);
    assert!(after.contains(&super::uniform_groups::RED));
    assert_eq!(after, before);
}

#[test]
fn adding_a_vertex_only_scene_placement_is_refused_without_mutation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = super::uniform_groups::renderer(
        &context,
        vec![super::uniform_groups::group(
            302,
            0,
            0.0,
            [1.0, 0.0, 0.0, 1.0],
        )],
    );
    let before = super::uniform_groups::pixels(&mut renderer, &context);
    assert!(
        before.contains(&super::uniform_groups::RED),
        "group colour draws"
    );
    let objects = renderer.scene_mut().instance_handles().count();
    let result = renderer
        .scene_mut()
        .add_instance(super::super::fixture::object([0, 0, 0], 1, 1), true);
    assert!(
        matches!(
            &result,
            Err(crate::instances::InstanceError::RecordsPlacement { mesh: 1, format: 0 })
        ),
        "retained add error: {result:?}"
    );
    assert_eq!(renderer.scene_mut().instance_handles().count(), objects);
    let after = super::uniform_groups::pixels(&mut renderer, &context);
    assert!(after.contains(&super::uniform_groups::RED));
    assert_eq!(after, before);
}
