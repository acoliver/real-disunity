use super::groups::{group_program, registered_group_program};
use super::refusal::assert_group_refusal_preserves_scene;
use super::*;
use crate::object::prepared::GameProgramError;
use crate::object::{GroupDraw, InstanceGroup};

fn candidate(group: InstanceGroup) -> GameMaterialPrograms {
    let mut programs = GameMaterialPrograms::default();
    programs.register(group_program());
    programs.register(super::super::declared_casters::game_program(1));
    programs.register_group(group).unwrap();
    programs
}

fn group_with(
    draw: GroupDraw,
    format: u16,
    count: u32,
    bytes: Vec<u8>,
    bounds: [glam::Vec3; 2],
) -> InstanceGroup {
    InstanceGroup {
        id: 31,
        format,
        choice: 0,
        bounds,
        count,
        data: crate::object::GroupData::Records(bytes.into()),
        draw,
    }
}

fn valid_draw() -> GroupDraw {
    GroupDraw {
        material: 1,
        mesh: 2,
        level: 0,
        indices: 0..6,
        winding: crate::object::Winding::Ordinary,
    }
}

fn valid_group() -> InstanceGroup {
    group_with(
        valid_draw(),
        0,
        1,
        vec![0; 32],
        [glam::Vec3::splat(-0.3), glam::Vec3::splat(0.3)],
    )
}

fn group_scene() -> RenderScene {
    super::super::declared_casters::declared_scene_with_engine_stream_placement()
}

fn installed_baseline() -> GameMaterialPrograms {
    super::super::declared_casters::programs(1)
}

#[test]
fn records_format_placement_is_refused_without_groups() {
    let mut program = group_program();
    program.format_id = 1;
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    assert_group_refusal_preserves_scene(
        &programs,
        &group_scene(),
        &installed_baseline(),
        |error| {
            matches!(
                error,
                GameProgramError::RecordsPlacement { format: 1, mesh: 1 }
            )
        },
    );
}

#[test]
fn group_program_must_use_records_stream() {
    let mut programs = GameMaterialPrograms::default();
    let mut program = super::super::declared_casters::game_program(0);
    program.streams = crate::object::InstanceStreams::Engine;
    programs.register(program);
    programs.register(super::super::declared_casters::game_program(1));
    programs.register_group(valid_group()).unwrap();
    assert_group_refusal_preserves_scene(
        &programs,
        &group_scene(),
        &installed_baseline(),
        |error| matches!(error, GameProgramError::GroupProgramStreams { format: 0 }),
    );
}

#[test]
fn group_material_must_exist() {
    let mut group = valid_group();
    group.draw.material = 99;
    assert_group_refusal_preserves_scene(
        &candidate(group),
        &group_scene(),
        &installed_baseline(),
        |error| {
            matches!(
                error,
                GameProgramError::GroupMaterial {
                    group: 31,
                    material: 99
                }
            )
        },
    );
}

#[test]
fn group_mesh_must_exist() {
    let mut group = valid_group();
    group.draw.mesh = 99;
    assert_group_refusal_preserves_scene(
        &candidate(group),
        &group_scene(),
        &installed_baseline(),
        |error| {
            matches!(
                error,
                GameProgramError::GroupMesh {
                    group: 31,
                    mesh: 99
                }
            )
        },
    );
}

#[test]
fn group_level_must_exist() {
    let mut group = valid_group();
    group.draw.level = 99;
    assert_group_refusal_preserves_scene(
        &candidate(group),
        &group_scene(),
        &installed_baseline(),
        |error| {
            matches!(
                error,
                GameProgramError::GroupLevel {
                    group: 31,
                    mesh: 2,
                    level: 99
                }
            )
        },
    );
}

#[test]
fn group_level_format_must_match() {
    let mut group = valid_group();
    group.draw.mesh = 1;
    assert_group_refusal_preserves_scene(
        &candidate(group),
        &group_scene(),
        &installed_baseline(),
        |error| {
            matches!(
                error,
                GameProgramError::GroupLevelFormat {
                    group: 31,
                    format: 0
                }
            )
        },
    );
}

fn invalid_indices(start: u32, end: u32) {
    let mut group = valid_group();
    group.draw.indices = start..end;
    assert_group_refusal_preserves_scene(
        &candidate(group),
        &group_scene(),
        &installed_baseline(),
        |error| {
            matches!(error, GameProgramError::GroupIndices { group: 31, start: got_start, end: got_end }
            if got_start == start && got_end == end)
        },
    );
}

#[test]
fn group_indices_must_be_nonempty_and_in_range() {
    invalid_indices(3, 3);
    invalid_indices(4, 2);
    invalid_indices(0, 99);
}

#[test]
fn group_record_length_must_match_count_and_stride() {
    let mut group = valid_group();
    group.data = crate::object::GroupData::Records(vec![0; 31].into());
    assert_group_refusal_preserves_scene(
        &candidate(group),
        &group_scene(),
        &installed_baseline(),
        |error| {
            matches!(
                error,
                GameProgramError::GroupRecordLength {
                    group: 31,
                    expected: 32,
                    actual: 31
                }
            )
        },
    );
}

fn invalid_bounds(bounds: [glam::Vec3; 2]) {
    let mut group = valid_group();
    group.bounds = bounds;
    assert_group_refusal_preserves_scene(
        &candidate(group),
        &group_scene(),
        &installed_baseline(),
        |error| matches!(error, GameProgramError::GroupBounds { group: 31 }),
    );
}

#[test]
fn group_bounds_must_be_finite_and_ordered() {
    invalid_bounds([glam::Vec3::ONE, glam::Vec3::ZERO]);
    invalid_bounds([glam::Vec3::ZERO, glam::Vec3::splat(f32::INFINITY)]);
}

#[test]
fn engine_and_records_program_is_refused() {
    let mut programs = GameMaterialPrograms::default();
    programs.register(group_program());
    programs.register(super::super::declared_casters::game_program(1));
    let mut group = valid_group();
    group.draw.mesh = 2;
    programs.register_group(group).unwrap();
    let mut program = super::super::declared_casters::game_program(0);
    program.streams =
        crate::object::InstanceStreams::EngineAndRecords(crate::object::RecordStream {
            stride: 32,
            fields: Vec::new(),
        });
    programs.register(program);
    assert_group_refusal_preserves_scene(
        &programs,
        &group_scene(),
        &installed_baseline(),
        |error| {
            matches!(
                error,
                GameProgramError::StreamLayout {
                    format: 0,
                    slot: None,
                    entry_point,
                    field,
                    reason,
                } if entry_point == "vs_game"
                    && field == "instance streams"
                    && reason == "record streams are validated but not drawable in this slice"
            )
        },
    );
}

#[test]
fn records_format_placement_is_refused() {
    let mut records_programs = GameMaterialPrograms::default();
    records_programs.register(group_program());
    let mut group = valid_group();
    group.draw.mesh = 1;
    records_programs.register_group(group).unwrap();
    let scene = declared_scene();
    assert_group_refusal_preserves_scene(
        &records_programs,
        &scene,
        &super::super::declared_casters::programs(0),
        |error| {
            matches!(
                error,
                GameProgramError::RecordsPlacement { format: 0, mesh: 1 }
            )
        },
    );
}

#[test]
fn group_material_import_table_must_exist() {
    use worldrunner_render_program::binding::{
        BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind,
        ResourceLayout,
    };
    let mut program = group_program();
    program.materials.clear();
    let semantic = EngineSemantic::named("game.group_material");
    program.material_layout = ResourceLayout::new(vec![ResourceBinding {
        at: BindingAddress { set: 1, binding: 0 },
        source: BindingSource::Engine(semantic),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Uniform { min_size: 16 },
    }]);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    programs.register(super::super::declared_casters::game_program(1));
    programs.register_group(valid_group()).unwrap();
    assert_group_refusal_preserves_scene(
        &programs,
        &group_scene(),
        &installed_baseline(),
        |error| {
            matches!(
                error,
                GameProgramError::GroupMaterialImports {
                    group: 31,
                    material: 1
                }
            )
        },
    );
}

#[test]
fn records_placement_added_after_upload_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .add_instance(super::super::fixture::object([0, 0, 0], 1, 1), true)
        .unwrap();
    let refused = renderer
        .scene_mut()
        .set_game_material_programs(&registered_group_program());
    assert!(
        matches!(
            refused,
            Err(DrawError::GameProgram(GameProgramError::RecordsPlacement {
                format: 0,
                mesh: 1
            }))
        ),
        "a placement added after upload refuses the records format: {refused:?}"
    );
}
