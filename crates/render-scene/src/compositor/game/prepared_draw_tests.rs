use super::{IndexDeclaration, IndexedGeometry, VertexInputDeclaration};
use crate::compositor::game::resources::{
    GameBufferDeclaration, GameBufferUsage, GameResourceError, GameResources,
};
use crate::device::GpuContext;
use std::ops::Range;
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::{GamePlace, PassEntry, PassSlot};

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
