//! A game buffer the device cannot create is refused like any other declaration, never a panic.
use super::{GameBufferDeclaration, GameBufferUsage, GameResourceError, GameResources};
use crate::compositor::game::resources::SharedTextures;
use worldrunner_render_gpu::submission::SubmissionAuthority;

/// Resources on a device whose buffers are at most 1 KiB, with no census capacity set, so the
/// device refuses what the census admits.
fn resources() -> GameResources {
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
        SharedTextures::default(),
    )
}

fn vertices(resources: &GameResources, len: usize) -> Result<(), GameResourceError> {
    resources
        .declare_buffer(&GameBufferDeclaration {
            label: "DL_Mesh vertices",
            usage: GameBufferUsage::Vertex,
            contents: &vec![7; len],
        })
        .map(|_| ())
}

#[test]
fn a_buffer_the_device_cannot_create_is_refused_and_holds_nothing() {
    let resources = resources();
    let refused = vertices(&resources, 2048).unwrap_err();
    assert!(
        matches!(&refused, GameResourceError::Allocation { label, .. } if label == "DL_Mesh vertices"),
        "{refused}"
    );
    assert_eq!(resources.bytes(), 0);
    assert_eq!(resources.runtime().live_bytes(), 0);
    vertices(&resources, 512).unwrap();
    assert_eq!(resources.bytes(), 512);
}

#[test]
fn a_declaration_the_device_memory_cannot_hold_is_refused_by_name_before_creation() {
    let resources = resources();
    let census = resources.authority.census().clone();
    census.set_capacity(1000);
    let refused = vertices(&resources, 1024).unwrap_err();
    assert!(
        matches!(&refused, GameResourceError::Memory(refusal)
            if refusal.owner == "DL_Mesh vertices" && refusal.bytes == 1024 && refusal.free == 1000),
        "{refused}"
    );
    assert_eq!(census.snapshot().total(), 0);
    assert_eq!(resources.runtime().live_bytes(), 0);
    vertices(&resources, 512).unwrap();
    assert_eq!(census.free(), Some(1000 - 512));
}

#[test]
fn uniform_declarations_validate_and_count_each_buffer() {
    let resources = resources();
    let initial = [1_u8, 2, 3, 4];
    let second = [5_u8; 8];
    let buffers = resources
        .declare_uniforms("uniforms", &[4, 8], Some(&[&initial, &second]))
        .unwrap();
    assert_eq!(buffers.len(), 2);
    assert_eq!(resources.bytes(), 12);
    assert!(matches!(
        resources.declare_uniforms("uniforms", &[4, 8], Some(&[&initial])),
        Err(GameResourceError::Declaration { .. })
    ));
    assert!(matches!(
        resources.declare_uniforms("uniforms", &[4], Some(&[&[1, 2]])),
        Err(GameResourceError::Declaration { .. })
    ));
    assert!(matches!(
        resources.declare_uniforms("uniforms", &[0], None),
        Err(GameResourceError::Declaration { .. })
    ));
    assert_eq!(resources.bytes(), 12);
}

#[test]
fn a_late_bad_uniform_size_leaves_no_partial_batch() {
    let resources = resources();
    let census = resources.authority.census().clone();
    let refused = resources
        .declare_uniforms("uniforms", &[16, 0], None)
        .unwrap_err();
    assert!(matches!(refused, GameResourceError::Declaration { .. }));
    assert_eq!(resources.bytes(), 0);
    assert_eq!(resources.runtime().live_bytes(), 0);
    assert_eq!(census.snapshot().total(), 0);
    let buffers = resources.declare_uniforms("uniforms", &[16], None).unwrap();
    assert_eq!(buffers.len(), 1);
    assert_eq!(resources.bytes(), 16);
    assert!(matches!(
        resources.declare_uniforms("uniforms", &[u64::MAX], None),
        Err(GameResourceError::Declaration { .. })
    ));
    assert_eq!(resources.bytes(), 16);
}

#[test]
fn a_late_census_refusal_leaves_no_partial_batch() {
    let resources = resources();
    let census = resources.authority.census().clone();
    census.set_capacity(32);
    let refused = resources
        .declare_uniforms("uniforms", &[16, 16, 16], None)
        .unwrap_err();
    assert!(matches!(refused, GameResourceError::Memory(_)));
    assert_eq!(resources.bytes(), 0);
    assert_eq!(resources.runtime().live_bytes(), 0);
    assert_eq!(census.snapshot().total(), 0);
    let buffers = resources
        .declare_uniforms("uniforms", &[16, 16], None)
        .unwrap();
    assert_eq!(buffers.len(), 2);
    assert_eq!(resources.bytes(), 32);
}

#[test]
fn a_late_bad_initial_length_leaves_no_partial_batch() {
    let resources = resources();
    let initial = [1_u8; 16];
    let refused = resources
        .declare_uniforms("uniforms", &[16, 8], Some(&[&initial, &[1, 2]]))
        .unwrap_err();
    assert!(matches!(refused, GameResourceError::Declaration { .. }));
    assert_eq!(resources.bytes(), 0);
    assert_eq!(resources.runtime().live_bytes(), 0);
    let buffers = resources
        .declare_uniforms("uniforms", &[16, 8], Some(&[&initial, &[1_u8; 8]]))
        .unwrap();
    assert_eq!(buffers.len(), 2);
    assert_eq!(resources.bytes(), 24);
}
