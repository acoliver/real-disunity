use super::check_depth_write;
use super::{GameDraw, IndexDeclaration, IndexedGeometry, VertexInputDeclaration};
use crate::compositor::game::PassTarget;
use crate::compositor::game::resources::{
    GameBuffer, GameBufferDeclaration, GameBufferUsage, GameResourceError, GameResources,
};
use crate::device::GpuContext;
use std::sync::Arc;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::FrameError;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, GameFeatureId, GamePassId, PassDeclaration, ResourceRef,
};
use worldrunner_render_post::{PassEntry, PassSlot};
use worldrunner_render_program::binding::{
    BindingAddress, BindingSource, EngineSemantic, ResourceBinding, ResourceKind, ResourceLayout,
};
use worldrunner_render_program::module::{
    StageDeclarations, StageKind, StageModule, StageProgram, StageSource,
};
use worldrunner_render_program::runtime::ExternalSet;
use worldrunner_render_program::state::{DepthState, RasterState, StencilState};

const FEATURE: GameFeatureId = GameFeatureId::new("prepared_draw");
const PREPARED_DRAW: GamePassId = GamePassId {
    feature: FEATURE,
    pass: "prepared-draw",
    index: 0,
};

#[test]
fn shadow_texture_is_not_lent_when_the_frame_handle_is_not_prepared() {
    let resources = noop_resources();
    resources.install_shadow_handle(super::super::shadows::FrameShadowHandle::default());
    let device = wgpu::Device::noop(&wgpu::DeviceDescriptor::default()).0;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("unpublished shadow"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });

    assert!(!resources.lends_current_shadow(&texture));
}

fn stencil_target(read_only: Option<bool>) -> PassTarget {
    let mut pass = PassDeclaration::new(PassSlot::Game(PREPARED_DRAW));
    pass.depth = read_only.map(|read_only| AttachmentDeclaration {
        resource: ResourceRef::new("depth"),
        format: wgpu::TextureFormat::Depth32FloatStencil8,
        size: [8, 8],
        samples: 1,
        load: AttachmentLoad::Load,
        store: wgpu::StoreOp::Store,
        read_only,
    });
    PassTarget::in_plan(&[pass], PassEntry::new(PassSlot::Game(PREPARED_DRAW))).unwrap()
}

fn stencil_writer(
    target: &PassTarget,
    depth: Option<DepthState>,
) -> worldrunner_render_program::state::RenderState {
    let mut state = target.render_state(RasterState {
        cull: None,
        front_face: wgpu::FrontFace::Ccw,
        alpha_to_coverage: false,
    });
    state.depth = depth;
    state.stencil = Some(StencilState {
        ops: wgpu::StencilState {
            write_mask: 0xff,
            ..Default::default()
        },
        reference: 0,
    });
    state
}

#[test]
fn stencil_admission_checks_read_only_with_and_without_depth_state() {
    let target = stencil_target(Some(true));
    let entry = target.entry();
    for state in [
        stencil_writer(&target, None),
        stencil_writer(
            &target,
            Some(DepthState {
                test: wgpu::CompareFunction::Always,
                write: false,
                bias: wgpu::DepthBiasState::default(),
            }),
        ),
    ] {
        let result = check_depth_write("stencil test", &target, &state);
        assert!(
            matches!(result, Err(FrameError::FeaturePreparation { ref reason, .. })
            if reason == &format!("pass {entry}: the draw writes stencil the pass attaches depth read-only"))
        );
    }
}

#[test]
fn stencil_admission_accepts_writable_and_refuses_missing_attachment() {
    let writable = stencil_target(Some(false));
    assert!(check_depth_write("stencil test", &writable, &stencil_writer(&writable, None)).is_ok());
    let missing = stencil_target(None);
    let result = check_depth_write("stencil test", &missing, &stencil_writer(&missing, None));
    assert!(
        matches!(result, Err(FrameError::FeaturePreparation { reason, .. })
        if reason == format!("pass {}: the draw writes stencil the pass attaches no stencil for", missing.entry()))
    );
}

fn resources() -> (GpuContext, GameResources) {
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let resources = GameResources::new(
        context.device(),
        context.submission(),
        super::super::resources::SharedTextures::default(),
    );
    (context, resources)
}

fn noop_resources() -> GameResources {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits {
            max_buffer_size: 1024,
            ..wgpu::Limits::default()
        },
        ..wgpu::DeviceDescriptor::default()
    });
    GameResources::new(
        &device,
        &SubmissionAuthority::new(queue),
        super::super::resources::SharedTextures::default(),
    )
}

fn assert_uniform_declarations(resources: &GameResources) {
    let initial = [9_u8; 16];
    assert!(
        resources
            .declare_uniforms("declared uniforms", &[16, 8], Some(&[&initial, &[]]))
            .is_err()
    );
    assert_eq!(
        resources.bytes(),
        0,
        "a bad initial length declares nothing"
    );
    let buffers = resources
        .declare_uniforms("declared uniforms", &[16, 8], None)
        .unwrap();
    assert_eq!(buffers.len(), 2);
    assert_eq!(resources.bytes(), 24);
    drop(buffers);
}

#[test]
fn declared_inputs_are_checked() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (_context, resources) = resources();
    assert_uniform_declarations(&resources);
    let vertex = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "declared vertices",
            usage: GameBufferUsage::Vertex,
            contents: &[1_u8; 16],
        })
        .unwrap();
    let index = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "declared indices",
            usage: GameBufferUsage::Index,
            contents: &[0_u8; 12],
        })
        .unwrap();
    let input = resources
        .vertex_input(
            vertex,
            4,
            wgpu::VertexStepMode::Vertex,
            vec![wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 0,
                shader_location: 0,
            }],
        )
        .unwrap();
    assert_eq!(input.stride, 4);
    let indices = resources
        .indices(index, wgpu::IndexFormat::Uint32, 0..3)
        .unwrap();
    assert_eq!(indices.format, wgpu::IndexFormat::Uint32);
    assert_eq!(indices.count, 3);

    assert!(matches!(
        resources.indices(vertex, wgpu::IndexFormat::Uint32, 0..3),
        Err(GameResourceError::Usage { .. })
    ));
    assert!(matches!(
        resources.vertex_input(index, 4, wgpu::VertexStepMode::Vertex, Vec::new()),
        Err(GameResourceError::Usage { .. })
    ));

    let foreign = noop_resources();
    let foreign_buffer = foreign
        .declare_buffer(&GameBufferDeclaration {
            label: "foreign vertices",
            usage: GameBufferUsage::Vertex,
            contents: &[1_u8; 16],
        })
        .unwrap();
    assert!(matches!(
        resources.vertex_input(foreign_buffer, 4, wgpu::VertexStepMode::Vertex, Vec::new()),
        Err(GameResourceError::Foreign(_))
    ));
}

fn indexed_test_inputs(resources: &GameResources) -> (GameBuffer, GameBuffer) {
    let vertices = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "declared vertices",
            usage: GameBufferUsage::Vertex,
            contents: &[1_u8; 16],
        })
        .unwrap();
    let indices = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "declared indices",
            usage: GameBufferUsage::Index,
            contents: &[0_u8; 12],
        })
        .unwrap();
    (vertices, indices)
}

fn indexed_test_program(
    resources: &GameResources,
) -> (
    worldrunner_render_program::runtime::GraphicsProgram,
    ExternalSet,
) {
    let external = resources
        .runtime()
        .external_set(ResourceLayout::new(vec![ResourceBinding {
            at: BindingAddress { set: 0, binding: 0 },
            source: BindingSource::Engine(EngineSemantic::named("unused")),
            visibility: wgpu::ShaderStages::FRAGMENT,
            kind: ResourceKind::Uniform { min_size: 16 },
        }]))
        .unwrap();
    let source = "@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); } @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }";
    let stage = |kind, entry: &str| {
        StageProgram::new(
            StageModule {
                source: StageSource::Wgsl(Arc::from(source)),
                entry_point: entry.to_owned(),
                kind,
            },
            StageDeclarations::default(),
        )
        .unwrap()
    };
    let vertex = stage(StageKind::Vertex, "vs");
    let fragment = stage(StageKind::Fragment, "fs");
    let program = resources
        .runtime()
        .graphics_program_in(&vertex, &fragment, std::slice::from_ref(&external))
        .unwrap();
    (program, external)
}

fn indexed_test_geometry(vertices: GameBuffer, indices: GameBuffer) -> IndexedGeometry {
    IndexedGeometry {
        vertices: vec![VertexInputDeclaration {
            buffer: vertices,
            stride: 4,
            step: wgpu::VertexStepMode::Vertex,
            attributes: Vec::new(),
        }],
        indices: IndexDeclaration {
            buffer: indices,
            format: wgpu::IndexFormat::Uint32,
            range: 0..3,
        },
        instances: 0..1,
    }
}

#[test]
fn indexed_geometry_refuses_wrong_roles() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (_context, resources) = resources();
    let (vertices, indices) = indexed_test_inputs(&resources);
    let (program, layout) = indexed_test_program(&resources);
    let wrong_vertices = indexed_test_geometry(indices, indices);
    let result = GameDraw::indexed(
        "indexed role test",
        resources.clone(),
        program.clone(),
        wrong_vertices,
        layout.clone(),
        Vec::new(),
    );
    match result {
        Err(error) => assert_eq!(
            error.to_string(),
            "game buffer declared indices is a Index buffer, not vertex data"
        ),
        Ok(_) => panic!("wrong vertex role unexpectedly returned a GameDraw"),
    }
    let wrong_indices = indexed_test_geometry(vertices, vertices);
    let result = GameDraw::indexed(
        "indexed role test",
        resources,
        program,
        wrong_indices,
        layout,
        Vec::new(),
    );
    match result {
        Err(error) => assert_eq!(
            error.to_string(),
            "game buffer declared vertices is a Vertex buffer, not indices"
        ),
        Ok(_) => panic!("wrong index role unexpectedly returned a GameDraw"),
    }
}
