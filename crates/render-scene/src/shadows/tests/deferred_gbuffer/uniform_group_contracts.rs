//! Refusal, import-table and held-frame contracts for uniform groups.
use super::uniform_groups::{
    GREEN, RED, SEMANTIC, Selected, group, pixels, program, registrations, renderer,
};
use super::*;
use crate::draw::{DeclaredFrame, PreparedReplacements};
use crate::object::prepared::GameProgramError;
use crate::object::{GameMaterialInputUpdate, GameMaterialPrograms, GroupData};
use std::sync::Arc;
use worldrunner_render_plan::{SceneReplacements, SceneTexture, TexelFormat, TextureColorSpace};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};

fn rendered_error(context: &GpuContext, mut renderer: ShadowedScene) -> String {
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    render_target(&mut renderer, &mut scheduler, context, &view(), &target)
        .unwrap_err()
        .to_string()
}

#[test]
fn oversized_prefix_and_unaligned_prefix_are_refused_with_group_identity() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut oversized = group(211, 0, 0.0, [1.0, 0.0, 0.0, 1.0]);
    oversized.data = GroupData::Uniform {
        semantic: EngineSemantic::named(SEMANTIC),
        prefix: Arc::from([0_u8; 48]),
    };
    let error = rendered_error(&context, renderer(&context, vec![oversized]));
    assert!(
        error.contains("group 211") && error.contains("48 bytes, longer than its block of 32"),
        "{error}"
    );
    let mut unaligned = group(212, 0, 0.0, [1.0, 0.0, 0.0, 1.0]);
    unaligned.data = GroupData::Uniform {
        semantic: EngineSemantic::named(SEMANTIC),
        prefix: Arc::from([0_u8; 10]),
    };
    let error = rendered_error(&context, renderer(&context, vec![unaligned]));
    assert!(
        error.contains("group 212") && error.contains("10 bytes, not a multiple of 4"),
        "{error}"
    );
}

#[test]
fn unknown_uniform_semantic_is_refused_with_group_id() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut selected = group(213, 0, 0.0, [1.0, 0.0, 0.0, 1.0]);
    selected.data = GroupData::Uniform {
        semantic: EngineSemantic::named("test.not_imported"),
        prefix: Arc::from([0_u8; 32]),
    };
    let error = rendered_error(&context, renderer(&context, vec![selected]));
    assert!(
        error.contains("group 213") && error.contains("test.not_imported"),
        "{error}"
    );
}

#[test]
fn records_data_is_refused_for_vertex_only_group_program() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut selected = group(214, 0, 0.0, [1.0, 0.0, 0.0, 1.0]);
    selected.data = GroupData::Records(Arc::from([0_u8; 24]));
    assert!(rendered_error(&context, renderer(&context, vec![selected])).contains("group 214"));
}

#[test]
fn uniform_data_is_refused_for_a_records_group_program() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut renderer = shadowed(
        &context,
        &super::declared_casters::declared_scene_without_declared_placements(),
        settings(),
    )
    .unwrap();
    let mut programs = registrations();
    programs.register(super::groups::group_program().with_choice(2));
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    let mut selected = group(219, 2, 0.0, [1.0, 0.0, 0.0, 1.0]);
    selected.data = GroupData::Uniform {
        semantic: EngineSemantic::named(SEMANTIC),
        prefix: Arc::from([0_u8; 32]),
    };
    let source = Arc::new(Selected(Arc::new(parking_lot::Mutex::new(DeclaredFrame {
        groups: vec![selected],
        constants: Vec::new(),
    }))));
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    assert!(rendered_error(&context, renderer).contains("group 219"));
}

#[test]
fn group_records_update_is_refused_for_a_uniform_group_without_mutation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let mut programs = registrations();
    programs
        .register_group(group(215, 0, 0.0, [1.0, 0.0, 0.0, 1.0]))
        .unwrap();
    let mut scene = shadowed(
        &context,
        &super::declared_casters::declared_scene_without_declared_placements(),
        settings(),
    )
    .unwrap();
    scene
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    scene.scene_mut().set_deferred_route(Some(route()));
    let before = pixels(&mut scene, &context);
    assert!(before.contains(&RED));
    let result = scene.scene_mut().update_game_material_inputs(
        0,
        &[GameMaterialInputUpdate::GroupRecords {
            group: 215,
            bytes: Arc::from([0_u8; 32]),
        }],
    );
    let error = result.expect_err("a records update of a uniform group is refused");
    assert!(error.to_string().contains("group 215"), "{error}");
    assert_eq!(pixels(&mut scene, &context), before);
}

#[test]
fn held_frame_submits_its_red_block_after_same_id_changes_to_green() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = Arc::new(Selected(Arc::new(parking_lot::Mutex::new(DeclaredFrame {
        groups: vec![group(216, 0, 0.0, [1.0, 0.0, 0.0, 1.0])],
        constants: Vec::new(),
    }))));
    let mut renderer = renderer(&context, vec![group(216, 0, 0.0, [1.0, 0.0, 0.0, 1.0])]);
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source.clone())));
    let target = OffscreenTarget::new(context.device(), view().viewport()).unwrap();
    let color = target.color_attachment();
    let depth = target.depth_attachment();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            renderer.encode_with(
                &context,
                &view(),
                crate::compositor::ColorDepth {
                    color: &color,
                    depth: &depth,
                },
                encoder,
                &mut scheduler,
            )
        })
        .map_err(worldrunner_render_gpu::submission::PrepareError::into_error)
        .unwrap();
    let held = renderer.scene_mut().gbuffer_texture(0).unwrap();
    *source.0.lock() = DeclaredFrame {
        groups: vec![group(216, 0, 0.0, [0.0, 1.0, 0.0, 1.0])],
        constants: Vec::new(),
    };
    prepared.submit().unwrap().index().unwrap();
    let held_pixels = read_rgba8(&context, &held);
    assert!(
        held_pixels.contains(&RED) && !held_pixels.contains(&GREEN),
        "the held frame draws its old block"
    );
    let next = pixels(&mut renderer, &context);
    assert!(
        next.contains(&GREEN) && !next.contains(&RED),
        "the next frame reads the replacement block"
    );
}

fn sampled_program(texture: u32) -> crate::object::GameMaterialProgram {
    let texture_semantic = EngineSemantic::named("game.additional_texture");
    let uniform_semantic = EngineSemantic::named(SEMANTIC);
    let mut imports = crate::object::GameMaterialImports::default();
    imports.insert(
        texture_semantic.clone(),
        crate::object::GameImportSource::ResidentTexture(TextureHandle::from_raw(texture)),
    );
    let mut value = program(0).with_imports(1, imports);
    value.material_layout = ResourceLayout::new(vec![
        ResourceBinding {
            at: BindingAddress { set: 1, binding: 0 },
            source: BindingSource::Engine(texture_semantic),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Texture {
                dimension: wgpu::TextureViewDimension::D2,
                sample: wgpu::TextureSampleType::Float { filterable: false },
                multisampled: false,
            },
        },
        ResourceBinding {
            at: BindingAddress { set: 1, binding: 1 },
            source: BindingSource::Engine(uniform_semantic),
            visibility: wgpu::ShaderStages::VERTEX,
            kind: ResourceKind::Uniform { min_size: 32 },
        },
    ]);
    value.stages.vertex.source = StageSource::Wgsl(Arc::from(
        "struct Group { offset: vec2<f32>, colour: vec4<f32>, }; @group(1) @binding(1) var<uniform> selected: Group; @vertex fn vs_selected(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(position.xy + selected.offset, position.z, 1.0); }",
    ));
    value.stages.fragment = StageModule {
        source: StageSource::Wgsl(Arc::from(
            "@group(1) @binding(0) var imported: texture_2d<f32>; @fragment fn fs_selected() -> @location(0) vec4<f32> { return textureLoad(imported, vec2<i32>(0, 0), 0); }",
        )),
        entry_point: "fs_selected".into(),
        kind: StageKind::Fragment,
    };
    value
}

#[test]
fn resident_texture_replacement_refreshes_import_without_program_reinstall() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::declared_casters::declared_scene_without_declared_placements();
    let selected = Arc::new(Selected(Arc::new(parking_lot::Mutex::new(DeclaredFrame {
        groups: vec![group(217, 0, 0.0, [1.0; 4])],
        constants: Vec::new(),
    }))));
    let mut first = registrations();
    first.register(sampled_program(0));
    let replacement = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Linear,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![31, 197, 83, 255].into(),
    };
    let prepared = PreparedReplacements::new(
        &scene,
        &SceneReplacements {
            textures: vec![(TextureHandle::from_raw(0), replacement)],
            meshes: Vec::new(),
        },
    )
    .unwrap();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&first)
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(selected.clone())));
    // sRGB 220 is 182.5 in linear bytes, so either neighbour is right.
    let grey = pixels(&mut renderer, &context);
    assert!(grey.contains(&[182, 182, 182, 255]) || grey.contains(&[183, 183, 183, 255]));
    let (gpu, pipelines) = renderer.scene_and_pipelines_mut();
    gpu.replace_resources_prepared(context.device(), context.submission(), pipelines, &prepared)
        .unwrap();
    assert!(pixels(&mut renderer, &context).contains(&[31, 197, 83, 255]));
}

#[test]
fn installing_a_vertex_only_program_over_a_placed_format_is_refused() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::declared_casters::declared_scene();
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    let count = renderer.scene_mut().instance_handles().count();
    let result = renderer
        .scene_mut()
        .set_game_material_programs(&registrations());
    assert!(
        matches!(
            result,
            Err(crate::draw::DrawError::GameProgram(
                GameProgramError::RecordsPlacement { format: 0, mesh: 1 }
            ))
        ),
        "{result:?}"
    );
    assert_eq!(renderer.scene_mut().instance_handles().count(), count);
}

#[test]
fn unchanged_uniform_group_reuses_its_buffer_and_set_without_upload() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::declared_casters::declared_scene_without_declared_placements();
    let source = Arc::new(Selected(Arc::new(parking_lot::Mutex::new(DeclaredFrame {
        groups: vec![group(218, 0, 0.0, [1.0, 0.0, 0.0, 1.0])],
        constants: Vec::new(),
    }))));
    let mut renderer = shadowed(&context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&registrations())
        .unwrap();
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source.clone())));
    let uploaded = || context.submission().upload_staging().uploaded_bytes;
    assert!(pixels(&mut renderer, &context).contains(&RED));
    let identity = renderer.scene_mut().declared_group_identity_for_test(218);
    let buffer = renderer.scene_mut().declared_group_buffer_for_test(218);
    assert!(identity.is_some() && buffer.is_some());
    let before_unchanged = uploaded();
    assert!(pixels(&mut renderer, &context).contains(&RED));
    let unchanged = uploaded() - before_unchanged;
    let scene = renderer.scene_mut();
    assert_eq!(scene.declared_group_identity_for_test(218), identity);
    assert_eq!(scene.declared_group_buffer_for_test(218), buffer);
    *source.0.lock() = DeclaredFrame {
        groups: vec![group(218, 0, 0.0, [0.0, 1.0, 0.0, 1.0])],
        constants: Vec::new(),
    };
    assert!(pixels(&mut renderer, &context).contains(&GREEN));
    assert_ne!(
        renderer.scene_mut().declared_group_buffer_for_test(218),
        buffer,
        "a changed block takes a new buffer"
    );
    // Setup and the transition to an empty selection are outside the measured frame.
    source.0.lock().groups.clear();
    pixels(&mut renderer, &context);
    let before_empty = uploaded();
    pixels(&mut renderer, &context);
    assert_eq!(
        unchanged,
        uploaded() - before_empty,
        "an unchanged frame uploads nothing for the group"
    );
}

fn sized_program(
    choice: u16,
    vertex_bytes: usize,
    fragment_bytes: usize,
    min_size: u64,
) -> crate::object::GameMaterialProgram {
    let vertex_fields = (0..vertex_bytes / 16)
        .map(|i| format!("v{i}: vec4<f32>,"))
        .collect::<Vec<_>>()
        .concat();
    let fragment_fields = (0..fragment_bytes / 16)
        .map(|i| format!("f{i}: vec4<f32>,"))
        .collect::<Vec<_>>()
        .concat();
    let mut value = program(choice);
    value.stages.vertex.source = StageSource::Wgsl(Arc::from(format!(
        "struct U {{ {vertex_fields} }}; @group(1) @binding(0) var<uniform> u: U; @vertex fn vs_selected(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> {{ return vec4<f32>(p + u.v0.xyz * 0.0, 1.0); }}"
    )));
    value.stages.fragment.source = StageSource::Wgsl(Arc::from(format!(
        "struct U {{ {fragment_fields} }}; @group(1) @binding(0) var<uniform> u: U; @fragment fn fs_selected() -> @location(0) vec4<f32> {{ return vec4<f32>(u.f{}); }}",
        fragment_bytes / 16 - 1
    )));
    value.material_layout = ResourceLayout::new(vec![ResourceBinding {
        at: BindingAddress { set: 1, binding: 0 },
        source: BindingSource::Engine(EngineSemantic::named(SEMANTIC)),
        visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
        kind: ResourceKind::Uniform { min_size },
    }]);
    value
}

fn assert_uniform_block_case(context: &GpuContext, id: u64, minimum: u64, block: usize) {
    let mut programs = GameMaterialPrograms::default();
    let base = sized_program(0, 32, 48, minimum);
    let variant = sized_program(0, 32, 64, minimum);
    programs.register(base.with_slot_variant(1, variant.stages));
    let mut selected = group(id, 0, 0.0, [1.0, 0.0, 0.0, 1.0]);
    let mut bytes = vec![0_u8; block];
    // The slot reads byte 48 even when the declared minimum pads the block to 80.
    bytes[48..64].copy_from_slice(&[0, 0, 128, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 63]);
    selected.data = GroupData::Uniform {
        semantic: EngineSemantic::named(SEMANTIC),
        prefix: bytes.into(),
    };
    let scene = super::declared_casters::declared_scene_without_declared_placements();
    let mut renderer = shadowed(context, &scene, settings()).unwrap();
    renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    let source = Arc::new(Selected(Arc::new(parking_lot::Mutex::new(DeclaredFrame {
        groups: vec![selected.clone()],
        constants: Vec::new(),
    }))));
    renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(source)));
    assert!(
        pixels(&mut renderer, context).contains(&RED),
        "exact maximum block {block} draws the last field"
    );
    let mut too_long = selected;
    let GroupData::Uniform { semantic, prefix } = too_long.data else {
        unreachable!()
    };
    let mut extra = prefix.to_vec();
    extra.extend_from_slice(&[0; 16]);
    too_long.data = GroupData::Uniform {
        semantic,
        prefix: extra.into(),
    };
    let mut invalid_renderer = shadowed(context, &scene, settings()).unwrap();
    invalid_renderer
        .scene_mut()
        .set_game_material_programs(&programs)
        .unwrap();
    let invalid_source = Arc::new(Selected(Arc::new(parking_lot::Mutex::new(DeclaredFrame {
        groups: vec![too_long],
        constants: Vec::new(),
    }))));
    invalid_renderer
        .scene_mut()
        .set_deferred_route(Some(route().with_group_source(invalid_source)));
    let error = rendered_error(context, invalid_renderer);
    assert!(
        error.contains(&format!("group {id} "))
            && error.contains(&format!("longer than its block of {block}")),
        "{error}"
    );
}

#[test]
fn largest_stage_and_minimum_block_sizes_accept_exact_prefix_and_refuse_longer() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    for (id, minimum, block) in [(230, 16, 64), (231, 80, 80)] {
        assert_uniform_block_case(&context, id, minimum, block);
    }
}
