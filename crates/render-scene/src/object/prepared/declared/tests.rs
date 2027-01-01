use super::*;
use crate::device::GpuContext;
use crate::object::game_material::FrameConstantBlock;
use crate::object::prepared::declared::ResolvedImport;
use crate::object::{
    GameImportSource, GameMaterialImports, GameMaterialInputUpdate, GameStageSources,
};
use std::sync::Arc;
use worldrunner_render_plan::{AttributeFormat, DeclaredAttribute, DeclaredVertexFormat};
use worldrunner_render_program::binding::EngineSemantic;
use worldrunner_render_program::module::{StageKind, StageModule, StageSource};

fn position_format() -> DeclaredVertexFormat {
    DeclaredVertexFormat {
        name: "position".into(),
        skinned: false,
        stride: 12,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    }
}

fn stages() -> GameStageSources {
    let source = StageSource::Wgsl(Arc::from(
        "@vertex fn vs_game() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }",
    ));
    GameStageSources::new(
        StageModule {
            source: source.clone(),
            entry_point: "vs_game".into(),
            kind: StageKind::Vertex,
        },
        StageModule {
            source,
            entry_point: "vs_game".into(),
            kind: StageKind::Vertex,
        },
        None,
    )
}

fn texture(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("declared resident texture"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn fixture() -> (
    PreparedObjects,
    wgpu::Device,
    worldrunner_render_gpu::census::MemoryCensus,
) {
    let context = GpuContext::shared_for_test().expect("test device");
    let census = context.submission().census().clone();
    let authority = context.submission().clone();
    let mut objects = PreparedObjects::new(authority, Vec::new(), None);
    let unpack = DeclaredUnpack::new(
        context.device(),
        &census,
        &worldrunner_render_plan::RenderScene::new(worldrunner_render_plan::SceneParts {
            resources: worldrunner_render_plan::SceneResources::new(Vec::new(), Vec::new())
                .expect("empty resources"),
            geometry: worldrunner_render_plan::SceneGeometry::new(Vec::new(), Vec::new())
                .expect("empty geometry"),
            terrain: None,
            effects: None,
        })
        .expect("empty scene"),
    )
    .expect("unpack");
    objects = objects.declaring(&[position_format()], unpack);
    (objects, context.device().clone(), census)
}

#[test]
fn declared_texture_import_uploads_once() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let red = texture(&device);
    let mut imports = GameMaterialImports::default();
    imports.insert(
        EngineSemantic::named("game.albedo"),
        GameImportSource::ResidentTexture(worldrunner_render_plan::TextureHandle::from_raw(0)),
    );
    let program = GameMaterialProgram::new(0, stages()).with_imports(1, imports);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    let before = census.snapshot();
    objects
        .set_game_programs(&programs, &device, &census, &[red])
        .unwrap();
    let after = census.snapshot();
    assert_eq!(
        after.get(worldrunner_render_gpu::census::ResourceClass::Texture),
        before.get(worldrunner_render_gpu::census::ResourceClass::Texture),
        "resident texture import uploads nothing twice"
    );
    let resolutions = objects.declared_import_resolutions();
    assert_eq!(resolutions.len(), 1);
    assert_eq!(
        resolutions[0],
        ResolvedImport {
            format_id: 0,
            material: 1,
            semantic: "game.albedo".into(),
            identity: (0, 0),
            uploaded: false,
        }
    );
}

#[test]
fn declared_imports_invalidate_on_replacement() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let red = texture(&device);
    let mut imports = GameMaterialImports::default();
    imports.insert(
        EngineSemantic::named("game.albedo"),
        GameImportSource::ResidentTexture(worldrunner_render_plan::TextureHandle::from_raw(0)),
    );
    let program = GameMaterialProgram::new(0, stages()).with_imports(1, imports);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    objects
        .set_game_programs(&programs, &device, &census, &[red])
        .unwrap();
    assert_eq!(objects.declared_import_resolutions().len(), 1);
    let before = objects.declared.materials[&(0, 0)].tables[&1].clone();
    let refresh = objects
        .prepare_declared_import_refresh(&[texture(&device)])
        .unwrap();
    objects.install_declared_import_refresh(refresh);
    let after = &objects.declared.materials[&(0, 0)].tables[&1];
    assert!(
        !Arc::ptr_eq(&before, after),
        "replacement installs its resolved table"
    );
    assert_eq!(objects.declared_import_resolutions().len(), 1);
}

#[test]
fn declared_skin_palette_import_without_poses_is_refused_by_name() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let mut imports = GameMaterialImports::default();
    imports.insert(
        EngineSemantic::named("game.skin"),
        GameImportSource::ResidentSkinPalette,
    );
    let program = GameMaterialProgram::new(0, stages()).with_imports(1, imports);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    let error = objects
        .set_game_programs(&programs, &device, &census, &[])
        .unwrap_err();
    let message = error.to_string();
    assert!(message.contains("game.skin"), "{message}");
    assert!(
        message.contains("requires a scene with skin poses"),
        "{message}"
    );
}

fn input_program() -> GameMaterialProgram {
    let mut program = GameMaterialProgram::new(0, stages());
    program.stages.vertex = StageModule {
        source: StageSource::Wgsl(Arc::from(
            "@group(3) @binding(1) var<storage, read> instance_data: array<vec4<f32>>;
@vertex fn vs_game(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4<f32> { return instance_data[vertex % 4u]; }",
        )),
        entry_point: "vs_game".into(),
        kind: StageKind::Vertex,
    };
    program.instance_stride = 16;
    program.instance_data = Arc::from(
        (0_u8..4)
            .flat_map(|record| std::iter::repeat_n(record, 16))
            .collect::<Vec<_>>(),
    );
    program.frame_constants = vec![FrameConstantBlock {
        index: 2,
        bytes: 16,
    }];
    program
}

fn two_block_input_program() -> GameMaterialProgram {
    let mut program = input_program();
    program.frame_constants = vec![
        FrameConstantBlock {
            index: 0,
            bytes: 16,
        },
        FrameConstantBlock {
            index: 1,
            bytes: 16,
        },
    ];
    program
}

fn install_input_program(
    objects: &mut PreparedObjects,
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) {
    let mut programs = GameMaterialPrograms::default();
    programs.register(input_program());
    objects
        .set_game_programs(&programs, device, census, &[])
        .unwrap();
}

fn read_buffer(
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
) -> Vec<u8> {
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("declared readback"),
        size: buffer.size(),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("declared readback copy"),
    });
    encoder.copy_buffer_to_buffer(buffer, 0, &readback, 0, buffer.size());
    authority.submit_commands([encoder.finish()]).unwrap();
    authority.wait_submitted().unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    receiver.recv().unwrap().unwrap();
    let bytes = slice.get_mapped_range().unwrap().to_vec();
    readback.unmap();
    bytes
}

#[test]
fn declared_frame_constants_update_without_reregistration() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    install_input_program(&mut objects, &device, &census);
    objects.authority().wait_submitted().unwrap();
    let before = census.snapshot();
    let instance_before = read_buffer(
        objects.authority(),
        &device,
        &objects.declared_instance_buffer(0),
    );
    let frame_before = read_buffer(
        objects.authority(),
        &device,
        &objects.declared_frame_constants_buffer(0).unwrap(),
    );
    assert_eq!(frame_before, vec![0_u8; 16]);
    objects
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::FrameConstants {
                block: 2,
                bytes: Arc::from(vec![0xAB_u8; 16]),
            }],
        )
        .unwrap();
    objects.authority().wait_submitted().unwrap();
    assert_eq!(
        read_buffer(
            objects.authority(),
            &device,
            &objects.declared_frame_constants_buffer(0).unwrap()
        ),
        vec![0xAB_u8; 16]
    );
    assert_eq!(
        read_buffer(
            objects.authority(),
            &device,
            &objects.declared_instance_buffer(0)
        ),
        instance_before,
        "frame constants update leaves instance data untouched"
    );
    assert_eq!(census.snapshot(), before, "no allocation is made");
    let error = objects
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::FrameConstants {
                block: 2,
                bytes: Arc::from(vec![0_u8; 8]),
            }],
        )
        .unwrap_err();
    assert!(error.to_string().contains('2'), "{error}");
}

#[test]
fn declared_frame_constant_layout_uses_requested_alignment() {
    let program = two_block_input_program();
    for alignment in [64_u64, 256] {
        let (blocks, size) = super::inputs::frame_constant_layout(&program, alignment);
        assert_eq!(blocks[&0], (0, 16));
        assert_eq!(blocks[&1], (alignment, 16));
        assert_eq!(size, alignment + 16);
    }
}

#[test]
fn declared_import_of_an_undeclared_frame_block_is_refused_without_replacing_programs() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    install_input_program(&mut objects, &device, &census);
    let mut imports = GameMaterialImports::default();
    imports.insert(
        EngineSemantic::named("game.frame_constants"),
        GameImportSource::FrameConstants(9),
    );
    let mut programs = GameMaterialPrograms::default();
    programs.register(two_block_input_program().with_imports(1, imports));
    let error = objects
        .set_game_programs(&programs, &device, &census, &[])
        .unwrap_err();
    assert_eq!(
        error,
        GameProgramError::UnknownFrameConstantBlock {
            format: 0,
            block: 9,
        }
    );
    assert!(objects.declared.materials.contains_key(&(0, 0)));
    assert_eq!(
        objects.declared.materials[&(0, 0)].program.frame_constants[0].index,
        2
    );
}

#[test]
fn declared_frame_constant_second_block_uses_device_alignment() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let mut programs = GameMaterialPrograms::default();
    programs.register(two_block_input_program());
    objects
        .set_game_programs(&programs, &device, &census, &[])
        .unwrap();
    let buffer = objects.declared_frame_constants_buffer(0).unwrap();
    let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
    assert_eq!(buffer.size(), alignment + 16);
    objects
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::FrameConstants {
                block: 0,
                bytes: Arc::from(vec![0x11_u8; 16]),
            }],
        )
        .unwrap();
    objects
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::FrameConstants {
                block: 1,
                bytes: Arc::from(vec![0x22_u8; 16]),
            }],
        )
        .unwrap();
    objects.authority().wait_submitted().unwrap();
    let bytes = read_buffer(objects.authority(), &device, &buffer);
    assert_eq!(&bytes[..16], &[0x11_u8; 16]);
    let second = usize::try_from(alignment).unwrap();
    assert_eq!(&bytes[second..second + 16], &[0x22_u8; 16]);
}

#[test]
fn declared_frame_constant_import_holds_the_selected_block_range() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let semantic = EngineSemantic::named("game.frame_constants");
    let mut imports = GameMaterialImports::default();
    imports.insert(semantic.clone(), GameImportSource::FrameConstants(1));
    let program = two_block_input_program().with_imports(1, imports);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    objects
        .set_game_programs(&programs, &device, &census, &[])
        .unwrap();
    let material = &objects.declared.materials[&(0, 0)];
    let imported = material.tables[&1].get(&semantic).unwrap();
    let ImportedResource::BufferRange {
        buffer,
        offset,
        size,
    } = imported
    else {
        panic!("frame constants import must retain a buffer range");
    };
    assert_eq!(*size, 16);
    assert_eq!(
        *offset,
        u64::from(device.limits().min_uniform_buffer_offset_alignment)
    );
    assert_eq!(
        *buffer,
        material.frame_constants.as_ref().unwrap().buffer.resource()
    );
}

#[test]
fn declared_instance_range_update_keeps_the_allocation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    install_input_program(&mut objects, &device, &census);
    let warm = GameMaterialInputUpdate::InstanceRecords {
        first: 1,
        count: 2,
        bytes: Arc::from(
            vec![0x11_u8; 16]
                .into_iter()
                .chain([0x22_u8; 16])
                .collect::<Vec<_>>(),
        ),
    };
    objects.update_game_material_inputs(0, &[warm]).unwrap();
    objects.authority().wait_submitted().unwrap();
    let before = census.snapshot();
    let entry_before = objects.declared_instance_entry(0);
    let (class_before, bytes_before) = (entry_before.class(), entry_before.bytes());
    let pixels_before = read_buffer(
        objects.authority(),
        &device,
        &objects.declared_instance_buffer(0),
    );
    objects
        .update_game_material_inputs(
            0,
            &[GameMaterialInputUpdate::InstanceRecords {
                first: 1,
                count: 2,
                bytes: Arc::from(
                    vec![0x33_u8; 16]
                        .into_iter()
                        .chain([0x44_u8; 16])
                        .collect::<Vec<_>>(),
                ),
            }],
        )
        .unwrap();
    objects.authority().wait_submitted().unwrap();
    assert_eq!(census.snapshot(), before, "census bytes do not grow");
    let entry_after = objects.declared_instance_entry(0);
    assert_eq!(
        (entry_after.class(), entry_after.bytes()),
        (class_before, bytes_before),
        "same census entry"
    );
    let pixels_after = read_buffer(
        objects.authority(),
        &device,
        &objects.declared_instance_buffer(0),
    );
    assert_ne!(pixels_after, pixels_before, "the backing bytes change");
    assert_eq!(&pixels_after[0..16], &[0_u8; 16], "record 0 stays");
    assert_eq!(&pixels_after[16..32], &[0x33_u8; 16], "record 1 updated");
    assert_eq!(&pixels_after[32..48], &[0x44_u8; 16], "record 2 updated");
    assert_eq!(&pixels_after[48..64], &[3_u8; 16], "record 3 stays");
}

#[test]
fn declared_shared_import_is_present_in_each_material_table() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let resident = texture(&device);
    let semantic = EngineSemantic::named("game.albedo");
    let mut imports = GameMaterialImports::default();
    imports.insert(
        semantic.clone(),
        GameImportSource::ResidentTexture(worldrunner_render_plan::TextureHandle::from_raw(0)),
    );
    let program = GameMaterialProgram::new(0, stages())
        .with_imports(1, imports.clone())
        .with_imports(2, imports);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    objects
        .set_game_programs(&programs, &device, &census, &[resident])
        .unwrap();
    for material in [1, 2] {
        assert!(
            objects.declared.materials[&(0, 0)].tables[&material]
                .get(&semantic)
                .is_some()
        );
    }
}

#[test]
fn declared_import_identity_includes_source_kind() {
    let texture =
        GameImportSource::ResidentTexture(worldrunner_render_plan::TextureHandle::from_raw(1));
    assert_ne!(
        super::imports::resource_identity(texture),
        super::imports::resource_identity(GameImportSource::FrameConstants(1))
    );
}

#[test]
fn declared_duplicate_frame_constant_index_is_refused_before_allocation() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    install_input_program(&mut objects, &device, &census);
    let before = census.snapshot();
    let mut duplicate = two_block_input_program();
    duplicate.frame_constants = vec![
        FrameConstantBlock {
            index: 0,
            bytes: 16,
        },
        FrameConstantBlock {
            index: 0,
            bytes: 32,
        },
    ];
    let mut programs = GameMaterialPrograms::default();
    programs.register(duplicate);
    let error = objects
        .set_game_programs(&programs, &device, &census, &[])
        .unwrap_err();
    assert!(
        error.to_string().contains("frame constant block 0"),
        "{error}"
    );
    assert_eq!(
        census.snapshot(),
        before,
        "refusal precedes buffer creation"
    );
    assert_eq!(
        objects.declared.materials[&(0, 0)].program.frame_constants[0].index,
        2
    );
}

#[test]
fn declared_skin_palette_import_resolves_when_scene_has_poses() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (_objects, device, _census) = fixture();
    let palette = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test skin palette"),
        size: 48,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let resource = imports::resolve_import(
        0,
        &EngineSemantic::named("game.skin"),
        GameImportSource::ResidentSkinPalette,
        &[],
        None,
        Some(&palette),
    )
    .unwrap();
    assert!(matches!(resource, ImportedResource::Buffer(buffer) if buffer == palette));
}

#[test]
fn declared_frame_constant_import_is_present_in_each_material_table() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let semantic = EngineSemantic::named("game.frame_constants");
    let mut imports = GameMaterialImports::default();
    imports.insert(semantic.clone(), GameImportSource::FrameConstants(2));
    let program = input_program()
        .with_imports(1, imports.clone())
        .with_imports(2, imports);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    objects
        .set_game_programs(&programs, &device, &census, &[])
        .unwrap();
    for material in [1, 2] {
        assert!(
            objects.declared.materials[&(0, 0)].tables[&material]
                .get(&semantic)
                .is_some()
        );
    }
}

#[test]
fn declared_imports_with_equal_raw_indices_keep_distinct_resources() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (mut objects, device, census) = fixture();
    let resident = texture(&device);
    let semantic = EngineSemantic::named("game.shared");
    let mut frame_import = GameMaterialImports::default();
    frame_import.insert(semantic.clone(), GameImportSource::FrameConstants(1));
    let mut texture_import = GameMaterialImports::default();
    texture_import.insert(
        semantic.clone(),
        GameImportSource::ResidentTexture(worldrunner_render_plan::TextureHandle::from_raw(1)),
    );
    let program = two_block_input_program()
        .with_imports(1, frame_import)
        .with_imports(2, texture_import);
    let mut programs = GameMaterialPrograms::default();
    programs.register(program);
    objects
        .set_game_programs(&programs, &device, &census, &[resident.clone(), resident])
        .unwrap();
    assert!(matches!(
        objects.declared.materials[&(0, 0)].tables[&1]
            .get(&semantic)
            .unwrap(),
        ImportedResource::BufferRange { .. }
    ));
    assert!(matches!(
        objects.declared.materials[&(0, 0)].tables[&2]
            .get(&semantic)
            .unwrap(),
        ImportedResource::Texture(_)
    ));
}

mod range_update;
mod records;
mod refresh;
#[test]
fn prepare_declared_import_refresh_preserves_skin_palette_import() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().expect("test device");
    let census = context.submission().census().clone();
    let palette = census
        .create_buffer(
            context.device(),
            "refresh skin palette",
            worldrunner_render_gpu::census::ResourceClass::Instance,
            &wgpu::BufferDescriptor {
                label: Some("refresh skin palette"),
                size: 48,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            },
        )
        .unwrap();
    let empty = worldrunner_render_plan::RenderScene::new(worldrunner_render_plan::SceneParts {
        resources: worldrunner_render_plan::SceneResources::new(Vec::new(), Vec::new()).unwrap(),
        geometry: worldrunner_render_plan::SceneGeometry::new(Vec::new(), Vec::new()).unwrap(),
        terrain: None,
        effects: None,
    })
    .unwrap();
    let unpack = DeclaredUnpack::new(context.device(), &census, &empty).unwrap();
    let mut objects = PreparedObjects::new(context.submission().clone(), Vec::new(), Some(palette))
        .declaring(&[position_format()], unpack);
    let semantic = EngineSemantic::named("game.skin_palette");
    let mut imports = GameMaterialImports::default();
    imports.insert(semantic.clone(), GameImportSource::ResidentSkinPalette);
    let mut programs = GameMaterialPrograms::default();
    programs.register(GameMaterialProgram::new(0, stages()).with_imports(1, imports));
    objects
        .set_game_programs(&programs, context.device(), &census, &[])
        .unwrap();
    let refresh = objects.prepare_declared_import_refresh(&[]).unwrap();
    assert_eq!(refresh.resolutions.len(), 1);
    assert_eq!(refresh.resolutions[0].semantic, "game.skin_palette");
}

#[test]
fn skinned_declared_pipeline_refuses_velocity_context() {
    use crate::renderer::{ScenePipelineOptions, ScenePipelines};
    use worldrunner_render_plan::{AttributeFormat, DeclaredAttribute};

    let _session = crate::test_support::SceneTestSession::acquire();
    let gpu = GpuContext::shared_for_test().expect("test device");
    let census = gpu.submission().census().clone();
    let pipelines = ScenePipelines::new(
        gpu.device(),
        ScenePipelineOptions {
            taa_velocity: true,
            ..ScenePipelineOptions::new(wgpu::TextureFormat::Rgba16Float, 1)
        },
    )
    .expect("velocity pipelines are supported");
    let format = DeclaredVertexFormat {
        name: "skinned-position".into(),
        skinned: true,
        stride: 12,
        attributes: vec![DeclaredAttribute {
            location: 0,
            offset: 0,
            format: AttributeFormat::Float32x3,
        }],
    };
    let empty = worldrunner_render_plan::RenderScene::new(worldrunner_render_plan::SceneParts {
        resources: worldrunner_render_plan::SceneResources::new(Vec::new(), Vec::new())
            .expect("empty resources"),
        geometry: worldrunner_render_plan::SceneGeometry::new(Vec::new(), Vec::new())
            .expect("empty geometry"),
        terrain: None,
        effects: None,
    })
    .expect("empty scene");
    let unpack = DeclaredUnpack::new(gpu.device(), &census, &empty).expect("unpack");
    let mut objects = PreparedObjects::new(gpu.submission().clone(), Vec::new(), None)
        .declaring(&[format], unpack);
    let mut programs = GameMaterialPrograms::default();
    programs.register(GameMaterialProgram::new(0, stages()));
    objects
        .set_game_programs(&programs, gpu.device(), &census, &[])
        .expect("the declared program registers");

    let refused = objects.declared_pipeline(pipelines.object_context(), 0, 1, 0);
    assert!(
        matches!(
            &refused,
            Err(worldrunner_render_program::error::ProgramError::UnsupportedState { what })
                if what.contains("skinned geometry")
        ),
        "a velocity context refuses a skinned declared pipeline: {:?}",
        refused.as_ref().err()
    );
}

#[path = "tests/choice_groups.rs"]
mod choice_groups;
