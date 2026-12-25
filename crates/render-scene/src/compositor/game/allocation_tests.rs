//! A game buffer the device cannot create is refused like any other declaration, never a panic.
use super::{
    GameBufferDeclaration, GameBufferUsage, GameResourceError, GameResources,
    GameTextureDeclaration,
};
use crate::compositor::game::resources::SharedTextures;
use crate::device::{AdapterClass, AdapterIdentity};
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
            if refusal.owner == "DL_Mesh vertices" && refusal.bytes == 1024 && refusal.free == 1000
                && refusal.class == worldrunner_render_gpu::census::ResourceClass::Mesh),
        "{refused}"
    );
    assert_eq!(census.snapshot().total(), 0);
    assert_eq!(resources.runtime().live_bytes(), 0);
    vertices(&resources, 512).unwrap();
    assert_eq!(census.free(), Some(1000 - 512));
}

#[test]
fn a_texture_with_texels_the_census_cannot_hold_is_a_memory_refusal() {
    use wgpu::TextureViewDimension::{D2, D3};
    let resources = resources();
    let census = resources.authority.census().clone();
    census.set_capacity(15);
    for dimension in [D2, D3] {
        let refused = resources.declare_texture(&GameTextureDeclaration {
            label: "grid",
            format: wgpu::TextureFormat::Rgba8Unorm,
            size: [2, 2, 1],
            dimension,
            mip_levels: 1,
            texels: Some(&[7; 16]),
        });
        assert!(
            matches!(&refused, Err(GameResourceError::Memory(refusal))
                if refusal.owner == "grid" && refusal.bytes == 16 && refusal.free == 15),
            "{dimension:?}: {refused:?}"
        );
        assert_eq!((resources.bytes(), census.snapshot().total()), (0, 0));
    }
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

fn integrated_identity(memory: Option<u64>) -> AdapterIdentity {
    AdapterIdentity {
        name: "fixture".to_owned(),
        class: AdapterClass::Integrated,
        backend: wgpu::Backend::Metal,
        memory: memory.map(worldrunner_render_gpu::adapter_memory::AdapterMemory::declared),
    }
}

#[test]
fn unknown_adapter_memory_gives_game_textures_a_finite_census_budget() {
    use crate::device::configure_memory_census;
    use wgpu::TextureViewDimension::D3;

    let resources = resources();
    let census = resources.authority.census().clone();
    configure_memory_census(&integrated_identity(None), &census);
    let refused = resources
        .declare_texture(&GameTextureDeclaration {
            label: "oversized game texture",
            format: wgpu::TextureFormat::Rgba8Unorm,
            size: [2048, 2048, 2048],
            dimension: D3,
            mip_levels: 1,
            texels: None,
        })
        .unwrap_err();
    assert!(
        matches!(&refused, GameResourceError::Memory(refusal)
            if refusal.owner == "oversized game texture"),
        "{refused}"
    );
    assert_eq!(resources.bytes(), 0);
    assert_eq!(census.snapshot().total(), 0);

    resources
        .declare_texture(&GameTextureDeclaration {
            label: "small game texture",
            format: wgpu::TextureFormat::Rgba8Unorm,
            size: [2, 2, 1],
            dimension: D3,
            mip_levels: 1,
            texels: None,
        })
        .unwrap();
    assert_eq!(resources.bytes(), 16);
    assert_eq!(census.snapshot().total(), 16);
}

#[test]
fn adapter_memory_is_used_unchanged_and_declared_capacity_wins() {
    use crate::device::configure_memory_census;
    use worldrunner_render_gpu::census::MemoryCensus;

    let known = MemoryCensus::new();
    configure_memory_census(&integrated_identity(Some(12 << 30)), &known);
    assert_eq!(known.device_local(), Some(12 << 30));
    assert_eq!(
        known.capacity(),
        Some((12 << 30) - worldrunner_render_gpu::census::HEADROOM_BYTES)
    );

    let stated = MemoryCensus::new();
    stated.set_capacity(3 << 30);
    configure_memory_census(&integrated_identity(Some(12 << 30)), &stated);
    assert_eq!(stated.capacity(), Some(3 << 30));

    let unknown = MemoryCensus::new();
    configure_memory_census(&integrated_identity(None), &unknown);
    assert_eq!(unknown.device_local(), Some(8 << 30));
    assert_eq!(
        unknown.capacity(),
        Some((8 << 30) - worldrunner_render_gpu::census::HEADROOM_BYTES)
    );

    for class in [
        AdapterClass::Software,
        AdapterClass::Virtual,
        AdapterClass::Other,
    ] {
        let identity = AdapterIdentity {
            name: "unclassified fixture".to_owned(),
            class,
            backend: wgpu::Backend::Vulkan,
            memory: Some(worldrunner_render_gpu::adapter_memory::AdapterMemory::declared(4 << 30)),
        };
        let census = MemoryCensus::new();
        configure_memory_census(&identity, &census);
        assert_eq!(census.device_local(), Some(8 << 30), "{class:?}");
    }
}
