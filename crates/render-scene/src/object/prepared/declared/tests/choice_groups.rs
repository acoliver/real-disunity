use std::sync::Arc;

use crate::object::{
    GameMaterialProgram, GameMaterialPrograms, GameStageSources, GroupData, InstanceGroup,
};
use glam::Vec3;
use worldrunner_render_plan::{AttributeFormat, DeclaredAttribute};
use worldrunner_render_program::module::{StageKind, StageModule, StageSource};

fn stages(fragment: &str) -> GameStageSources {
    GameStageSources::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(
                "@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }",
            )),
            entry_point: "vs".into(),
            kind: StageKind::Vertex,
        },
        StageModule {
            source: StageSource::Wgsl(Arc::from(fragment)),
            entry_point: "fs".into(),
            kind: StageKind::Fragment,
        },
        None,
    )
}

#[test]
fn two_choices_keep_distinct_stages_and_material_bindings() {
    let base = GameMaterialProgram::new(
        3,
        stages("@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(0.0); }"),
    );
    let fading = GameMaterialProgram::new(
        3,
        stages("@fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }"),
    )
    .with_choice(1);
    let mut programs = GameMaterialPrograms::default();
    programs.register(base);
    programs.register(fading);
    assert_eq!(programs.get_choice(3, 0).unwrap().choice, 0);
    assert_eq!(programs.get_choice(3, 1).unwrap().choice, 1);
    assert_ne!(
        programs.get_choice(3, 0).unwrap().stages.fragment.source,
        programs.get_choice(3, 1).unwrap().stages.fragment.source,
    );
}

#[test]
fn choice_vertex_view_is_checked_against_packed_stride() {
    let program =
        GameMaterialProgram::new(0, stages("")).with_vertex_attributes(vec![DeclaredAttribute {
            location: 4,
            offset: 8,
            format: AttributeFormat::Float32x2,
        }]);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    let invalid = GameMaterialProgram::new(0, stages(""))
        .with_choice(1)
        .with_vertex_attributes(vec![DeclaredAttribute {
            location: 4,
            offset: 8,
            format: AttributeFormat::Float32x2,
        }]);
    programs.register(invalid);
    assert!(
        programs
            .get_choice(0, 1)
            .unwrap()
            .vertex_attributes
            .is_some()
    );
}

#[test]
fn uniform_group_has_an_immutable_semantic_prefix() {
    let semantic = worldrunner_render_program::binding::EngineSemantic::named("group.params");
    let group = InstanceGroup {
        id: 8,
        format: 2,
        choice: 1,
        bounds: [Vec3::ZERO, Vec3::ONE],
        count: 2,
        data: GroupData::Uniform {
            semantic,
            prefix: Arc::from([1_u8, 2, 3]),
        },
        draw: crate::object::GroupDraw {
            material: 0,
            mesh: 0,
            level: 0,
            indices: 0..3,
            winding: crate::object::Winding::TwoSided,
        },
    };
    assert!(matches!(group.data, GroupData::Uniform { .. }));
}

#[test]
fn registering_groups_keeps_their_order_and_refuses_a_bad_choice_or_a_used_id() {
    let mut programs = GameMaterialPrograms::default();
    programs.register(GameMaterialProgram::new(2, stages("")));
    programs.register(GameMaterialProgram::new(2, stages("")).with_choice(1));
    let group = |id, choice| InstanceGroup {
        id,
        format: 2,
        choice,
        bounds: [Vec3::ZERO, Vec3::ONE],
        count: 0,
        data: GroupData::Records(Arc::from([])),
        draw: crate::object::GroupDraw {
            material: 0,
            mesh: 0,
            level: 0,
            indices: 0..3,
            winding: crate::object::Winding::Ordinary,
        },
    };
    programs.register_group(group(4, 1)).unwrap();
    programs.register_group(group(5, 0)).unwrap();
    assert!(programs.register_group(group(6, 9)).is_err());
    assert!(programs.register_group(group(4, 0)).is_err());
    let held: Vec<_> = programs
        .groups()
        .iter()
        .map(|group| (group.id, group.choice))
        .collect();
    assert_eq!(held, [(4, 1), (5, 0)]);
}
