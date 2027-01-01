use super::*;
use crate::object::{GroupDraw, InstanceGroup, InstanceStreams, RecordField, RecordStream};

const GROUP_WGSL: &str = r"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) colour: vec4<f32>,
}
@vertex fn vs_group(
    @location(0) position: vec3<f32>,
    @location(2) colour: vec4<f32>,
    @location(3) offset: vec4<f32>,
) -> VertexOutput {
    var output: VertexOutput;
    output.position = vec4<f32>(position + offset.xyz, 1.0);
    output.colour = colour;
    return output;
}
@fragment fn fs_group(input: VertexOutput) -> @location(0) vec4<f32> {
    return input.colour;
}
";

pub(crate) fn group_program() -> crate::object::GameMaterialProgram {
    let mut program = super::super::declared_casters::game_program(0);
    program.stages = GameStageSources::new(
        StageModule {
            source: StageSource::Wgsl(Arc::from(GROUP_WGSL)),
            entry_point: "vs_group".into(),
            kind: StageKind::Vertex,
        },
        StageModule {
            source: StageSource::Wgsl(Arc::from(GROUP_WGSL)),
            entry_point: "fs_group".into(),
            kind: StageKind::Fragment,
        },
        None,
    );
    program.streams = InstanceStreams::Records(RecordStream {
        stride: 32,
        fields: vec![
            RecordField {
                name: "colour".into(),
                location: 2,
                offset: 0,
                format: wgpu::VertexFormat::Float32x4,
            },
            RecordField {
                name: "offset".into(),
                location: 3,
                offset: 16,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    });
    program
}

pub(crate) fn registered_group_program() -> GameMaterialPrograms {
    let mut programs = GameMaterialPrograms::default();
    programs.register(group_program());
    let records: Vec<u8> = [
        [0.8_f32, 0.4, 0.2, 1.0, -0.55, 0.0, 0.0, 0.0],
        [0.4, 0.8, 0.2, 1.0, 0.55, 0.0, 0.0, 0.0],
    ]
    .into_iter()
    .flatten()
    .flat_map(f32::to_le_bytes)
    .collect();
    programs
        .register_group(InstanceGroup {
            id: 17,
            format: 0,
            choice: 0,
            bounds: [
                glam::Vec3::new(-0.85, -0.3, 0.0),
                glam::Vec3::new(0.85, 0.3, 0.0),
            ],
            count: 2,
            data: crate::object::GroupData::Records(records.into()),
            draw: GroupDraw {
                material: 1,
                mesh: 1,
                level: 0,
                indices: 0..6,
                winding: crate::object::Winding::Ordinary,
            },
        })
        .unwrap();
    programs
}

#[test]
fn records_group_draws_its_instances_on_first_and_later_frames() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registered_group_program())
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    let mut scheduler = lit_scheduler(&context);
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    for _ in 0..2 {
        render_target(&mut renderer, &mut scheduler, &context, &view(), &target).unwrap();
        let texture = renderer.scene_mut().gbuffer_texture(0).unwrap();
        let pixels = super::read_rgba8(&context, &texture);
        let width = texture.width() as usize;
        let red = pixels
            .iter()
            .position(|pixel| *pixel == [204, 102, 51, 255]);
        let green = pixels
            .iter()
            .position(|pixel| *pixel == [102, 204, 51, 255]);
        assert!(red.is_some(), "red instance is present at its own pixel");
        assert!(
            green.is_some(),
            "green instance is present at its own pixel"
        );
        let red_x = red.unwrap() % width;
        let green_x = green.unwrap() % width;
        assert!(red_x < width / 2, "red instance is on the left: x={red_x}");
        assert!(
            green_x > width / 2,
            "green instance is on the right: x={green_x}"
        );
        let middle = pixels[(texture.height() as usize / 2) * width + width / 2];
        assert_ne!(middle, [204, 102, 51, 255], "the group bounds leave a gap");
        assert_ne!(middle, [102, 204, 51, 255], "the group bounds leave a gap");
    }
}
