use super::*;
use crate::object::{GroupDraw, InstanceGroup, InstanceStreams, RecordStream};

fn records(mut program: GameMaterialProgram) -> GameMaterialProgram {
    program.streams = InstanceStreams::Records(RecordStream {
        stride: 16,
        fields: Vec::new(),
    });
    program
}

#[test]
fn records_program_resolves_its_imports_at_installation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let mut imports = GameMaterialImports::default();
    imports.insert(
        EngineSemantic::named("game.albedo"),
        GameImportSource::ResidentTexture(worldrunner_render_plan::TextureHandle::from_raw(0)),
    );
    let mut programs = GameMaterialPrograms::default();
    programs.register(records(
        GameMaterialProgram::new(0, stages()).with_imports(1, imports),
    ));
    objects
        .set_game_programs(&programs, &device, &census, &[texture(&device)])
        .unwrap();
    let installed = objects.declared_import_resolutions().to_vec();
    assert_eq!(installed.len(), 1, "installation resolves the import");
    let refresh = objects
        .prepare_declared_import_refresh(&[texture(&device)])
        .unwrap();
    objects.install_declared_import_refresh(refresh);
    assert_eq!(objects.declared_import_resolutions(), installed);
}

#[test]
fn set_three_group_without_unpack_range_is_refused_by_name() {
    let mut program = input_program();
    program.streams = InstanceStreams::Records(RecordStream {
        stride: 16,
        fields: Vec::new(),
    });
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    programs
        .register_group(InstanceGroup {
            id: 7,
            format: 0,
            choice: 0,
            bounds: [glam::Vec3::ZERO, glam::Vec3::ONE],
            count: 1,
            data: crate::object::GroupData::Records(Arc::from(vec![0_u8; 16])),
            draw: GroupDraw {
                material: 0,
                mesh: 0,
                level: 0,
                indices: 0..3,
                winding: crate::object::Winding::Ordinary,
            },
        })
        .unwrap();
    assert_eq!(
        super::super::group_checks::validate_group_unpack(programs.groups(), None),
        Err(GameProgramError::GroupUnpackMissing { group: 7 })
    );
}

#[test]
fn instance_records_without_set_three_are_refused_without_changes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let mut program = GameMaterialProgram::new(0, stages());
    program.instance_stride = 16;
    program.instance_data = Arc::from(vec![0x5A_u8; 64]);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    objects
        .set_game_programs(&programs, &device, &census, &[])
        .unwrap();
    let before = census.snapshot();
    let error = objects
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::InstanceRecords {
                first: 0,
                count: 1,
                bytes: Arc::from(vec![0xA5_u8; 16]),
            }],
        )
        .unwrap_err();
    assert_eq!(error, GameProgramError::NoInstanceData(0));
    assert_eq!(census.snapshot(), before, "refusal does not alter census");
}
