//! Program inputs, group updates and mesh replacements while a frame source owns the groups.
use super::selected_records::{
    SelectedSource as Source, prepass_scene, prepass_scheduler, selected_frame as selected,
    selected_renderer,
};
use super::selected_records_shared::{group, render_pixels, renderer};
use super::*;
use crate::draw::{DeclaredChoiceConstants, DeclaredFrame};
use crate::object::{GameMaterialInputUpdate, GroupData, InstanceGroup};
use parking_lot::Mutex;
use std::sync::Arc;

/// Multiplies the record colour by the first instance-data entry of the program.
fn tinted_vertex_stage() -> worldrunner_render_program::module::StageModule {
    use worldrunner_render_program::module::{StageKind, StageModule, StageSource};

    StageModule {
        source: StageSource::Wgsl(Arc::from(
            "@group(3) @binding(1) var<storage, read> instance_data: array<vec4<f32>>; struct Output { @builtin(position) position: vec4<f32>, @location(0) colour: vec4<f32> } @vertex fn vs_group(@location(0) position: vec3<f32>, @location(2) colour: vec4<f32>, @location(3) offset: vec4<f32>) -> Output { var output: Output; output.position = vec4<f32>(position + offset.xyz, 1.0); output.colour = colour * instance_data[0]; return output; }",
        )),
        entry_point: "vs_group".into(),
        kind: StageKind::Vertex,
    }
}

fn group_program_with_frame_constants() -> GameMaterialPrograms {
    use crate::object::game_material::FrameConstantBlock;
    use crate::object::{GameImportSource, GameMaterialImports};
    use worldrunner_render_program::binding::{
        BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind,
        ResourceLayout,
    };
    use worldrunner_render_program::module::{StageKind, StageModule, StageSource};

    let semantic = EngineSemantic::named("game.frame_constants");
    let mut program = super::groups::group_program();
    program.frame_constants = vec![FrameConstantBlock {
        index: 0,
        bytes: 16,
    }];
    let mut imports = GameMaterialImports::default();
    imports.insert(semantic.clone(), GameImportSource::FrameConstants(0));
    program = program.with_imports(1, imports);
    program.material_layout = ResourceLayout::new(vec![ResourceBinding {
        at: BindingAddress { set: 1, binding: 0 },
        source: BindingSource::Engine(semantic),
        visibility: wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Uniform { min_size: 16 },
    }]);
    let vertex = tinted_vertex_stage();
    program.instance_stride = 16;
    program.instance_data = rgba_bytes([1.0; 4]);
    let fragment = StageModule {
        source: StageSource::Wgsl(Arc::from(
            "@group(1) @binding(0) var<uniform> tint: vec4<f32>; struct Input { @builtin(position) position: vec4<f32>, @location(0) colour: vec4<f32> } @fragment fn fs_group(input: Input) -> @location(0) vec4<f32> { return input.colour * tint; }",
        )),
        entry_point: "fs_group".into(),
        kind: StageKind::Fragment,
    };
    program.stages = GameStageSources::new(vertex, fragment, None);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    programs
        .register_group(group(150, [0.8, 0.4, 0.2, 1.0], 0.0))
        .unwrap();
    programs
        .register_group(group(141, [1.0, 0.0, 0.0, 1.0], -0.4))
        .unwrap();
    programs
}

fn rgba_bytes(value: [f32; 4]) -> Arc<[u8]> {
    value
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>()
        .into()
}

/// A selected frame whose program reads `tint` from its only constant block.
fn tinted(groups: Vec<InstanceGroup>, tint: [f32; 4]) -> DeclaredFrame {
    DeclaredFrame {
        groups,
        constants: vec![DeclaredChoiceConstants {
            format: 0,
            choice: 0,
            scene: rgba_bytes(tint),
            frame: Arc::from([]),
        }],
    }
}

#[test]
fn sourced_constants_and_records_restore_registered_groups() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Source(Mutex::new(tinted(
        vec![group(150, [0.8, 0.4, 0.2, 1.0], 0.0)],
        [1.0, 0.5, 1.0, 1.0],
    ))));
    let mut renderer = selected_renderer(&context, source, &group_program_with_frame_constants());
    renderer
        .scene_mut()
        .update_game_material_inputs(
            0,
            &[
                GameMaterialInputUpdate::FrameConstants {
                    block: 0,
                    bytes: rgba_bytes([1.0, 0.5, 1.0, 1.0]),
                },
                GameMaterialInputUpdate::InstanceRecords {
                    first: 0,
                    count: 1,
                    bytes: rgba_bytes([0.5, 1.0, 1.0, 1.0]),
                },
            ],
        )
        .unwrap();
    let sourced = render_pixels(&mut renderer, &context);
    assert!(
        sourced.contains(&[102, 51, 51, 255]),
        "sourced group reads its own constants and the sent instance records"
    );
    renderer.scene_mut().set_deferred_route(Some(route()));
    let restored = render_pixels(&mut renderer, &context);
    assert!(
        restored.contains(&[102, 51, 51, 255]),
        "registered group reads both updated inputs"
    );
    let tinted_141 = |pixel: &[u8; 4]| matches!(pixel, [127 | 128, 0, 0, 255]);
    assert!(
        !sourced.iter().any(tinted_141),
        "the source does not select registered group 141"
    );
    assert!(
        restored.iter().any(tinted_141),
        "registered group 141 draws again with both updated inputs"
    );
}

#[test]
fn equal_sourced_registered_id_restores_before_record_update() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let same = group(150, [0.8, 0.4, 0.2, 1.0], 0.0);
    let source = Arc::new(Source(Mutex::new(selected(vec![same]))));
    let mut renderer = renderer(&context, source.clone());
    let registered_list = renderer.scene_mut().declared_group_list_for_test();
    let registered_group = registered_list
        .groups
        .iter()
        .find(|prepared| prepared.group.id == 150)
        .expect("registered group 150");
    let GroupData::Records(registered_bytes) = &registered_group.group.data else {
        panic!("registered group uses record data");
    };
    let sourced_bytes = {
        let frame = source.0.lock();
        let GroupData::Records(bytes) = &frame.groups[0].data else {
            panic!("sourced group uses record data");
        };
        bytes.clone()
    };
    assert_eq!(
        &sourced_bytes, registered_bytes,
        "sourced bytes equal registered bytes"
    );
    assert!(render_pixels(&mut renderer, &context).contains(&[204, 102, 51, 255]));
    renderer.scene_mut().set_deferred_route(Some(route()));
    let GroupData::Records(bytes) = group(150, [0.0, 0.0, 1.0, 1.0], 0.0).data else {
        unreachable!()
    };
    renderer
        .scene_mut()
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::GroupRecords { group: 150, bytes }],
        )
        .unwrap();
    let pixels = render_pixels(&mut renderer, &context);
    assert!(pixels.contains(&[0, 0, 255, 255]));
    assert!(!pixels.contains(&[204, 102, 51, 255]));
}

#[test]
fn constants_only_update_preserves_registered_and_sourced_group_lists() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Source(Mutex::new(tinted(
        vec![group(151, [1.0, 0.0, 0.0, 1.0], 0.0)],
        [1.0; 4],
    ))));
    let mut renderer = selected_renderer(&context, source, &group_program_with_frame_constants());
    let registered = renderer.scene_mut().declared_group_list_for_test();
    renderer
        .scene_mut()
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::FrameConstants {
                block: 0,
                bytes: rgba_bytes([1.0; 4]),
            }],
        )
        .unwrap();
    let after_registered = renderer.scene_mut().declared_group_list_for_test();
    assert!(
        Arc::ptr_eq(&registered, &after_registered),
        "registered list identity is retained"
    );
    render_pixels(&mut renderer, &context);
    let sourced = renderer.scene_mut().declared_group_list_for_test();
    renderer
        .scene_mut()
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::FrameConstants {
                block: 0,
                bytes: rgba_bytes([0.5; 4]),
            }],
        )
        .unwrap();
    let after_sourced = renderer.scene_mut().declared_group_list_for_test();
    assert!(
        Arc::ptr_eq(&sourced, &after_sourced),
        "sourced list identity is retained"
    );
}

#[test]
fn sourced_group_and_constants_batch_is_refused_without_changing_constants() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Source(Mutex::new(tinted(
        vec![group(151, [0.8, 0.4, 0.2, 1.0], 0.0)],
        [1.0; 4],
    ))));
    let mut renderer = selected_renderer(&context, source, &group_program_with_frame_constants());
    renderer
        .scene_mut()
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::FrameConstants {
                block: 0,
                bytes: rgba_bytes([1.0; 4]),
            }],
        )
        .unwrap();
    let old = render_pixels(&mut renderer, &context);
    let GroupData::Records(bytes) = group(151, [0.0, 1.0, 0.0, 1.0], 0.0).data else {
        unreachable!()
    };
    let result = renderer.scene_mut().update_game_material_inputs(
        0,
        &[
            GameMaterialInputUpdate::FrameConstants {
                block: 0,
                bytes: rgba_bytes([0.0, 0.0, 1.0, 1.0]),
            },
            GameMaterialInputUpdate::GroupRecords { group: 151, bytes },
        ],
    );
    assert!(
        matches!(
            result,
            Err(crate::draw::DrawError::GameProgram(
                crate::object::prepared::GameProgramError::SourcedGroupUpdate { group: 151 }
            ))
        ),
        "{result:?}"
    );
    let after = render_pixels(&mut renderer, &context);
    assert_eq!(after, old, "refused batch leaves both inputs unchanged");
    assert!(
        after.contains(&[204, 102, 51, 255]),
        "old constant still drives pixels"
    );
    assert!(
        !after.contains(&[0, 0, 255, 255]),
        "new constant was not applied"
    );
}

fn short_group_mesh() -> worldrunner_render_plan::SceneMesh {
    use worldrunner_render_plan::{DeclaredFormatId, DeclaredVertices, SceneMesh, SceneMeshLod};

    SceneMesh::new(vec![SceneMeshLod::declared(
        0,
        DeclaredVertices {
            format: DeclaredFormatId::from_raw(0),
            bytes: vec![0; 48].into(),
            unpack: Some([1.0; 4]),
        },
        vec![0, 1, 2].into(),
        ([-300, -300, 0], [300, 300, 0]),
    )])
    .unwrap()
}

#[test]
fn mesh_replacement_that_breaks_kept_registered_group_is_refused_while_sourced() {
    use crate::draw::PreparedReplacements;
    use worldrunner_render_plan::{MeshHandle, SceneReplacements};

    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::declared_casters::declared_scene_without_declared_placements();
    let source = Arc::new(Source(Mutex::new(selected(vec![group(
        151,
        [1.0, 0.0, 0.0, 1.0],
        0.0,
    )]))));
    let mut renderer =
        selected_renderer(&context, source, &super::groups::registered_group_program());
    let before = render_pixels(&mut renderer, &context);
    assert!(
        before.contains(&[255, 0, 0, 255]),
        "sourced frame draws before replacement"
    );
    let prepared = PreparedReplacements::new(
        &scene,
        &SceneReplacements {
            textures: Vec::new(),
            meshes: vec![(MeshHandle::from_raw(1), short_group_mesh())],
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
            Err(crate::draw::DrawError::GameProgram(
                crate::object::prepared::GameProgramError::GroupIndices {
                    group: 17,
                    start: 0,
                    end: 6
                }
            ))
        ),
        "replacement refusal: {result:?}"
    );
    let after = render_pixels(&mut renderer, &context);
    assert!(
        after.contains(&[255, 0, 0, 255]),
        "sourced frame still draws after refusal"
    );
    assert_eq!(
        after, before,
        "refused replacement leaves sourced pixels intact"
    );
}

/// The first G-buffer target of an unshadowed frame that draws the groups of `source`.
fn plain_depth_pixels(
    context: &GpuContext,
    source: Arc<Source>,
    shared_depth: bool,
) -> Vec<[u8; 4]> {
    let scene = prepass_scene();
    let pipelines = crate::renderer::ScenePipelines::new(
        context.device(),
        crate::renderer::ScenePipelineOptions {
            ssao: true,
            ..crate::renderer::ScenePipelineOptions::new(OffscreenTarget::SCENE_FORMAT, 1)
        },
    )
    .unwrap();
    let mut gpu = crate::test_support::upload_scene(
        context.device(),
        context.submission(),
        &scene,
        &pipelines,
    )
    .unwrap();
    gpu.set_game_material_programs(&super::groups::registered_group_program())
        .unwrap();
    let mut route = route().with_group_source(source);
    if shared_depth {
        route = route.with_frame_depth();
    }
    gpu.set_deferred_route(Some(route));
    let mut scheduler = prepass_scheduler(context, &scene, &gpu);
    let (color, depth) = crate::offscreen::scheduler::scene_attachments(&scheduler).unwrap();
    let mut encoder = context.submission().begin(context.device()).unwrap();
    scheduler
        .encoding()
        .encode_scene(
            context.device(),
            &mut encoder,
            crate::compositor::PrefixScene {
                gpu: &mut gpu,
                pipelines: &pipelines,
            },
            crate::compositor::ColorDepth {
                color: &color,
                depth: &depth,
            },
            crate::frame::FrameUniform::new(&view(), scene.effects()).unwrap(),
        )
        .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    read_rgba8(context, &gpu.gbuffer_texture(0).unwrap())
}

#[test]
fn sourced_groups_draw_the_same_pixels_with_shared_and_independent_depth_in_plain_scene() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Source(Mutex::new(selected(vec![group(
        161,
        [0.2, 0.6, 0.8, 1.0],
        0.0,
    )]))));
    let shared = plain_depth_pixels(&context, source.clone(), true);
    let independent = plain_depth_pixels(&context, source, false);
    assert!(
        shared.contains(&[51, 153, 204, 255]),
        "shared-depth plain scene draws sourced group"
    );
    assert!(
        independent.contains(&[51, 153, 204, 255]),
        "independent-depth plain scene draws sourced group"
    );
    assert_eq!(
        shared, independent,
        "depth mode does not change sourced group pixels"
    );
}

fn registered_renderer(context: &GpuContext, programs: &GameMaterialPrograms) -> ShadowedScene {
    let scene = super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(programs)
        .unwrap();
    renderer.scene_mut().set_deferred_route(Some(route()));
    renderer
}

#[test]
fn choice_one_group_updates_apply_without_a_choice_zero_program() {
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut registered = group(181, [1.0, 0.0, 0.0, 1.0], 0.0);
    registered.choice = 1;
    let mut half = registered.draw.clone();
    half.indices = 0..3;
    let mut programs = GameMaterialPrograms::default();
    programs.register(super::groups::group_program().with_choice(1));
    programs.register_group(registered).unwrap();
    let mut renderer = registered_renderer(&context, &programs);
    assert!(render_pixels(&mut renderer, &context).contains(&[255, 0, 0, 255]));

    let GroupData::Records(bytes) = group(181, [0.0, 0.0, 1.0, 1.0], 0.0).data else {
        panic!("records program uses record data");
    };
    let records = GameMaterialInputUpdate::GroupRecords { group: 181, bytes };
    renderer
        .scene_mut()
        .update_game_material_inputs(0, &[records])
        .unwrap();
    let blue_pixels = |pixels: Vec<[u8; 4]>| pixels.iter().filter(|pixel| **pixel == BLUE).count();
    let whole = blue_pixels(render_pixels(&mut renderer, &context));
    let select = GameMaterialInputUpdate::SelectDraw {
        group: 181,
        draw: half,
    };
    renderer
        .scene_mut()
        .update_game_material_inputs(0, &[select])
        .unwrap();
    let selected = blue_pixels(render_pixels(&mut renderer, &context));
    assert!(
        0 < selected && selected < whole,
        "one triangle of two is drawn: {selected} of {whole}"
    );
}

#[test]
fn an_update_to_a_format_without_a_program_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut programs = GameMaterialPrograms::default();
    programs.register(super::groups::group_program().with_choice(1));
    let mut renderer = registered_renderer(&context, &programs);
    let result = renderer.scene_mut().update_game_material_inputs(
        1,
        &[GameMaterialInputUpdate::FrameConstants {
            block: 0,
            bytes: Arc::from([0_u8; 16]),
        }],
    );
    assert!(
        matches!(
            result,
            Err(crate::draw::DrawError::GameProgram(
                crate::object::prepared::GameProgramError::NoProgram(1)
            ))
        ),
        "{result:?}"
    );
}

#[test]
fn two_program_choices_bind_their_own_set_three_instance_data() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut programs = GameMaterialPrograms::default();
    for (choice, tint, x) in [
        (0, [1.0, 0.0, 0.0, 1.0], -0.45),
        (1, [0.0, 1.0, 0.0, 1.0], 0.45),
    ] {
        let mut program = super::groups::group_program().with_choice(choice);
        program.stages.vertex = tinted_vertex_stage();
        program.instance_stride = 16;
        program.instance_data = rgba_bytes(tint);
        programs.register(program);
        let mut white = group(191 + u64::from(choice), [1.0; 4], x);
        white.choice = choice;
        programs.register_group(white).unwrap();
    }
    let mut renderer = registered_renderer(&context, &programs);
    let pixels = render_pixels(&mut renderer, &context);
    assert!(pixels.contains(&[255, 0, 0, 255]), "choice 0 draws red");
    assert!(pixels.contains(&[0, 255, 0, 255]), "choice 1 draws green");
}
