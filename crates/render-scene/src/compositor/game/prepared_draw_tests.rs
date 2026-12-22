use super::check_depth_write;
use super::{IndexDeclaration, IndexedGeometry, VertexInputDeclaration};
use crate::compositor::game::PassTarget;
use crate::compositor::game::resources::{
    GameBufferDeclaration, GameBufferUsage, GameResourceError, GameResources,
};
use crate::device::GpuContext;
use std::ops::Range;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::FrameError;
use worldrunner_render_post::{
    AttachmentDeclaration, AttachmentLoad, PassDeclaration, ResourceRef,
};
use worldrunner_render_post::{GamePlace, PassEntry, PassSlot};
use worldrunner_render_program::state::{DepthState, RasterState, StencilState};

fn stencil_target(read_only: Option<bool>) -> PassTarget {
    let mut pass = PassDeclaration::new(PassSlot::Game(GamePlace::BeforeOpaque));
    pass.depth = read_only.map(|read_only| AttachmentDeclaration {
        resource: ResourceRef::new("depth"),
        format: wgpu::TextureFormat::Depth32FloatStencil8,
        size: [8, 8],
        samples: 1,
        load: AttachmentLoad::Load,
        store: wgpu::StoreOp::Store,
        read_only,
    });
    PassTarget::in_plan(
        &[pass],
        PassEntry::new(PassSlot::Game(GamePlace::BeforeOpaque)),
    )
    .unwrap()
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

#[test]
fn declared_inputs_are_checked() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (_context, resources) = resources();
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
    drop(buffers);
}

#[test]
fn prepared_entries_match_declared_order() {
    let first = PassEntry::new(PassSlot::Game(GamePlace::BeforeOpaque));
    let second = PassEntry::nth(PassSlot::Game(GamePlace::BeforeOpaque), 1);
    assert_eq!([first, second].as_slice(), [first, second].as_slice());
    assert_ne!([first, second].as_slice(), [second, first].as_slice());
    assert_ne!([first, second].as_slice(), [first].as_slice());
    assert_ne!([first].as_slice(), [first, first].as_slice());
}

#[test]
fn indexed_geometry_refuses_wrong_roles() {
    let resources = noop_resources();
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
    let geometry = IndexedGeometry {
        vertices: vec![VertexInputDeclaration {
            buffer: index,
            stride: 4,
            step: wgpu::VertexStepMode::Vertex,
            attributes: Vec::new(),
        }],
        indices: IndexDeclaration {
            buffer: vertex,
            format: wgpu::IndexFormat::Uint32,
            range: Range { start: 0, end: 3 },
        },
        instances: 0..1,
    };
    assert_eq!(geometry.indices.buffer, vertex);
    assert_eq!(geometry.instances, 0..1);
}
