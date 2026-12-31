use super::*;

#[test]
fn admitted_buffer_creation_holds_charge_through_device_handoff() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    census.set_capacity(64);
    let buffer = census
        .create_admitted(&gpu.device, "admitted", ResourceClass::Mesh, 64, || {
            let refused = census
                .reserve(ResourceClass::Texture, "peer", 1)
                .unwrap_err();
            assert_eq!((refused.bytes, refused.free), (1, 0));
            assert_eq!(refused.owner, "peer");
            assert_eq!(refused.class, ResourceClass::Texture);
            assert!(refused.cause.is_none());
            assert_eq!(census.snapshot().total(), 0);
            let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("admitted"),
                size: 64,
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: false,
            });
            let bytes = buffer.size();
            (buffer, bytes)
        })
        .unwrap();
    let entry = buffer.entry();
    assert_eq!(entry.class(), ResourceClass::Mesh);
    assert_eq!(entry.bytes(), 64);
    assert_eq!(census.snapshot().owners(), &[("admitted".to_owned(), 64)]);
    drop(buffer);
    assert_eq!(census.free(), Some(64));
}

#[test]
fn admitted_texture_and_query_creation_hold_exact_fit_until_publication() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    census.set_capacity(64);
    let texture_descriptor = descriptor(
        [4, 4, 1],
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureDimension::D2,
    );
    let texture = census
        .create_admitted(&gpu.device, "texture", ResourceClass::Texture, 64, || {
            let refused = census.reserve(ResourceClass::Mesh, "peer", 1).unwrap_err();
            assert_eq!((refused.bytes, refused.free), (1, 0));
            assert_eq!(census.snapshot().total(), 0);
            let texture = gpu.device.create_texture(&texture_descriptor);
            (texture, 64)
        })
        .unwrap();
    assert_eq!(texture.entry().bytes(), 64);
    let clone = texture.clone();
    drop(texture);
    assert_eq!(census.free(), Some(0));
    drop(clone);
    assert_eq!(census.free(), Some(64));
    let queries = census
        .create_admitted(&gpu.device, "queries", ResourceClass::Staging, 64, || {
            let refused = census
                .reserve(ResourceClass::Texture, "peer", 1)
                .unwrap_err();
            assert_eq!((refused.bytes, refused.free), (1, 0));
            assert_eq!(census.snapshot().total(), 0);
            let queries = gpu.device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("queries"),
                ty: wgpu::QueryType::Occlusion,
                count: 8,
            });
            (queries, 64)
        })
        .unwrap();
    assert_eq!(queries.entry().bytes(), 64);
    assert_eq!(census.free(), Some(0));
}

#[test]
fn texture_validation_releases_nonzero_admission_for_exact_retry() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    census.set_capacity(64);
    let mut invalid = descriptor(
        [4, 4, 1],
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureDimension::D2,
    );
    invalid.usage = wgpu::TextureUsages::empty();
    let refused = census
        .create_texture(&gpu.device, "texture", ResourceClass::Texture, &invalid)
        .unwrap_err();
    assert!(matches!(
        refused.cause,
        Some(crate::configuration::DriverAllocationError::Validation(_))
    ));
    assert_eq!(refused.bytes, 64);
    assert_eq!(census.free(), Some(64));
    assert_eq!(census.snapshot(), CensusSnapshot::default());
    let mut valid = invalid;
    valid.usage = wgpu::TextureUsages::TEXTURE_BINDING;
    let texture = census
        .create_texture(&gpu.device, "texture", ResourceClass::Texture, &valid)
        .unwrap();
    assert_eq!(texture.entry().bytes(), 64);
    assert_eq!(census.free(), Some(0));
}

#[test]
fn direct_buffer_admission_covers_exact_fit_and_zero_size() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    census.set_capacity(4);
    let invalid = wgpu::BufferDescriptor {
        label: Some("exact-fit"),
        size: 4,
        usage: wgpu::BufferUsages::empty(),
        mapped_at_creation: false,
    };
    let refusal = census
        .create_buffer(&gpu.device, "exact-fit", ResourceClass::Mesh, &invalid)
        .unwrap_err();
    assert!(matches!(
        refusal.cause,
        Some(crate::configuration::DriverAllocationError::Validation(_))
    ));
    assert_eq!(census.free(), Some(4));
    assert_eq!(census.snapshot(), CensusSnapshot::default());
    let full = census
        .create_buffer(
            &gpu.device,
            "exact-fit",
            ResourceClass::Mesh,
            &wgpu::BufferDescriptor {
                usage: wgpu::BufferUsages::VERTEX,
                ..invalid
            },
        )
        .unwrap();
    assert_eq!(census.free(), Some(0));
    let empty = census
        .create_buffer_init(
            &gpu.device,
            "empty",
            ResourceClass::Uniform,
            &wgpu::util::BufferInitDescriptor {
                label: Some("empty"),
                contents: &[],
                usage: wgpu::BufferUsages::UNIFORM,
            },
        )
        .unwrap();
    assert_eq!(empty.size(), 0);
    assert_eq!(census.free(), Some(0));
    drop(full);
    assert_eq!(census.snapshot().get(ResourceClass::Uniform), 0);
    assert_eq!(census.free(), Some(4));
}

#[test]
fn init_admission_uses_padded_size_and_retry_releases_the_charge() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    census.set_capacity(4);
    let peer = census.reserve(ResourceClass::Mesh, "peer", 1).unwrap();
    let descriptor = wgpu::util::BufferInitDescriptor {
        label: Some("unaligned-init"),
        contents: &[1, 2, 3],
        usage: wgpu::BufferUsages::UNIFORM,
    };
    let refused = census
        .create_buffer_init(
            &gpu.device,
            "unaligned",
            ResourceClass::Uniform,
            &descriptor,
        )
        .unwrap_err();
    assert_eq!((refused.bytes, refused.free), (4, 3));
    assert_eq!(census.snapshot().total(), 0);
    drop(peer);
    let made = census
        .create_buffer_init(
            &gpu.device,
            "unaligned",
            ResourceClass::Uniform,
            &descriptor,
        )
        .unwrap();
    assert_eq!(made.size(), 4);
    assert_eq!(made.entry().bytes(), 4);
    assert_eq!(census.free(), Some(0));
    drop(made);
    assert_eq!(census.free(), Some(4));
}

fn descriptor(
    size: [u32; 3],
    format: wgpu::TextureFormat,
    mips: u32,
    dimension: wgpu::TextureDimension,
) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: size[2],
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    }
}

#[test]
fn query_validation_releases_nonzero_admission_for_exact_retry() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    let mut descriptor = wgpu::QuerySetDescriptor {
        label: Some("queries"),
        ty: wgpu::QueryType::Occlusion,
        count: wgpu::QUERY_SET_MAX_QUERIES + 1,
    };
    let bytes = u64::from(descriptor.count) * 8;
    census.set_capacity(bytes);
    let refused = census
        .create_query_set(&gpu.device, "queries", &descriptor)
        .unwrap_err();
    assert!(matches!(
        refused.cause,
        Some(crate::configuration::DriverAllocationError::Validation(_))
    ));
    assert_eq!(
        (refused.bytes, refused.class),
        (bytes, ResourceClass::Staging)
    );
    assert_eq!(census.snapshot(), CensusSnapshot::default());
    assert_eq!(census.free(), Some(bytes));
    descriptor.count = 8;
    census.set_capacity(64);
    let queries = census
        .create_query_set(&gpu.device, "queries", &descriptor)
        .unwrap();
    assert_eq!(census.free(), Some(0));
    drop(queries);
    assert_eq!(census.free(), Some(64));
}

#[test]
fn entries_count_until_they_drop() {
    let census = MemoryCensus::new();
    let mesh = census.track_owned(ResourceClass::Mesh, "mesh", 96);
    let page = census.track_owned(ResourceClass::TerrainPage, "page", 4096);
    let second = census.clone().track_owned(ResourceClass::Mesh, "mesh", 32);
    let snapshot = census.snapshot();
    assert_eq!(snapshot.get(ResourceClass::Mesh), 128);
    assert_eq!(snapshot.get(ResourceClass::TerrainPage), 4096);
    assert_eq!(snapshot.total(), 4224);
    drop((mesh, page));
    assert_eq!(census.snapshot().get(ResourceClass::Mesh), 32);
    drop(second);
    assert_eq!(census.snapshot(), CensusSnapshot::default());
}

#[test]
fn exact_u64_max_census_total_displays_without_overflow() {
    let census = MemoryCensus::new();
    let _texture = census.track_owned(ResourceClass::Texture, "texture", u64::MAX);
    assert_eq!(
        census.snapshot().to_string(),
        "total=18446744073709551615 texture=18446744073709551615 mesh=0 instance=0 terrain_page=0 shadow_map=0 render_target=0 uniform=0 staging=0 owners=texture=18446744073709551615"
    );
    assert_eq!(
        census.snapshot().owners(),
        &[("texture".to_owned(), u64::MAX)]
    );
}

#[test]
fn cross_class_u64_max_plus_one_total_displays_without_overflow() {
    let census = MemoryCensus::new();
    let _texture = census.track_owned(ResourceClass::Texture, "texture", u64::MAX);
    let _mesh = census.track_owned(ResourceClass::Mesh, "mesh", 1);
    assert_eq!(
        census.snapshot().to_string(),
        "total=18446744073709551616 texture=18446744073709551615 mesh=1 instance=0 terrain_page=0 shadow_map=0 render_target=0 uniform=0 staging=0 owners=texture=18446744073709551615,mesh=1"
    );
}

#[test]
fn clones_of_one_authority_share_its_census() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let authority = crate::submission::SubmissionAuthority::new(gpu.queue.clone());
    let clone = authority.clone();
    let entry = clone
        .census()
        .track_owned(ResourceClass::Instance, "test", 48);
    assert_eq!(
        authority.census().snapshot().get(ResourceClass::Instance),
        48
    );
    let other = crate::submission::SubmissionAuthority::new(gpu.queue);
    assert_eq!(other.census().snapshot().total(), 0);
    drop(entry);
    assert_eq!(authority.census().snapshot().total(), 0);
}

#[test]
fn the_report_line_names_every_class_in_order() {
    let census = MemoryCensus::new();
    let _shadow = census.track_owned(ResourceClass::ShadowMap, "shadow", 7);
    assert_eq!(
        census.snapshot().to_string(),
        "total=7 texture=0 mesh=0 instance=0 terrain_page=0 shadow_map=7 \
         render_target=0 uniform=0 staging=0 owners=shadow=7"
    );
}

#[test]
fn texture_bytes_cover_mips_layers_volumes_blocks_and_depth_backing() {
    use wgpu::TextureDimension::{D2, D3};
    use wgpu::TextureFormat::{Bc1RgbaUnorm, Depth24PlusStencil8, Rgba8Unorm};
    // 8x4 with 3 mips: 32 + 8 + 2 texels, two layers, four bytes.
    assert_eq!(
        texture_backing_bytes(&descriptor([8, 4, 2], Rgba8Unorm, 3, D2)),
        42 * 2 * 4
    );
    // A volume halves its depth per mip: 4x4x4 + 2x2x2 + 1x1x1 texels.
    assert_eq!(
        texture_backing_bytes(&descriptor([4, 4, 4], Rgba8Unorm, 3, D3)),
        (64 + 8 + 1) * 4
    );
    // BC1 packs 4x4 texels into 8 bytes; an 8x8 base is four blocks, its 4x4 mip one.
    assert_eq!(
        texture_backing_bytes(&descriptor([8, 8, 1], Bc1RgbaUnorm, 2, D2)),
        (4 + 1) * 8
    );
    // Depth/stencil counts the promoted 8-byte backing, as admission does.
    let mut msaa = descriptor([4, 4, 1], Depth24PlusStencil8, 1, D2);
    msaa.sample_count = 4;
    assert_eq!(texture_backing_bytes(&msaa), 16 * 8 * 4);
}

#[test]
fn created_resources_count_until_their_handles_drop() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    let vertices = census
        .create_buffer(
            &gpu.device,
            "mesh arena vertices",
            ResourceClass::Mesh,
            &wgpu::BufferDescriptor {
                label: Some("census vertices"),
                size: 256,
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: false,
            },
        )
        .unwrap();
    let uniform = census
        .create_buffer_init(
            &gpu.device,
            "census uniform",
            ResourceClass::Uniform,
            &wgpu::util::BufferInitDescriptor {
                label: Some("census uniform"),
                contents: &[0; 64],
                usage: wgpu::BufferUsages::UNIFORM,
            },
        )
        .unwrap();
    let target = descriptor(
        [16, 16, 1],
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureDimension::D2,
    );
    let target = census
        .create_texture(
            &gpu.device,
            "hdr post target",
            ResourceClass::RenderTarget,
            &target,
        )
        .unwrap();
    let snapshot = census.snapshot();
    assert_eq!(snapshot.get(ResourceClass::Mesh), vertices.size());
    assert_eq!(snapshot.get(ResourceClass::Uniform), 64);
    assert_eq!(snapshot.get(ResourceClass::RenderTarget), 16 * 16 * 4);
    assert_eq!(target.entry().bytes(), 1024);
    drop((vertices, uniform, target));
    assert_eq!(census.snapshot(), CensusSnapshot::default());
}

#[test]
fn a_refused_create_makes_nothing_and_counts_nothing() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    census.set_device_local(crate::census::HEADROOM_BYTES + 1024);
    let target = descriptor(
        [64, 64, 1],
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureDimension::D2,
    );
    let refused = census
        .create_texture(
            &gpu.device,
            "hdr post target",
            ResourceClass::RenderTarget,
            &target,
        )
        .unwrap_err();
    assert_eq!(refused.owner, "hdr post target");
    assert_eq!(refused.class, ResourceClass::RenderTarget);
    assert_eq!(refused.bytes, 64 * 64 * 4);
    let refused = census
        .create_buffer(
            &gpu.device,
            "mesh arena vertices",
            ResourceClass::Mesh,
            &wgpu::BufferDescriptor {
                label: Some("vertices"),
                size: 2048,
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: false,
            },
        )
        .unwrap_err();
    assert_eq!(refused.owner, "mesh arena vertices");
    let refused = census
        .create_buffer_init(
            &gpu.device,
            "post uniform",
            ResourceClass::Uniform,
            &wgpu::util::BufferInitDescriptor {
                label: Some("uniform"),
                contents: &[0; 2048],
                usage: wgpu::BufferUsages::UNIFORM,
            },
        )
        .unwrap_err();
    assert_eq!(refused.owner, "post uniform");
    assert_eq!(census.snapshot(), CensusSnapshot::default());
    assert_eq!(census.free(), Some(1024), "refusals hold nothing");
}

#[test]
fn created_resources_count_under_their_class_and_owner_until_they_drop() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    let vertices = census
        .create_buffer(
            &gpu.device,
            "mesh arena vertices",
            ResourceClass::Mesh,
            &wgpu::BufferDescriptor {
                label: Some("vertices"),
                size: 256,
                usage: wgpu::BufferUsages::VERTEX,
                mapped_at_creation: false,
            },
        )
        .unwrap();
    let target = descriptor(
        [16, 16, 1],
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureDimension::D2,
    );
    let target = census
        .create_texture(
            &gpu.device,
            "hdr post target",
            ResourceClass::RenderTarget,
            &target,
        )
        .unwrap();
    let snapshot = census.snapshot();
    assert_eq!(snapshot.get(ResourceClass::Mesh), 256);
    assert_eq!(snapshot.get(ResourceClass::RenderTarget), 1024);
    assert_eq!(
        snapshot.owners(),
        &[
            ("hdr post target".to_owned(), 1024),
            ("mesh arena vertices".to_owned(), 256),
        ]
    );
    assert!(snapshot.to_string().contains("owners="));
    drop(target);
    assert_eq!(
        census.snapshot().owners(),
        &[("mesh arena vertices".to_owned(), 256)]
    );
    drop(vertices);
    assert_eq!(census.snapshot(), CensusSnapshot::default());
}

#[test]
fn reserved_creates_skip_admission_and_count() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    census.set_device_local(crate::census::HEADROOM_BYTES);
    assert_eq!(census.free(), Some(0));
    let target = descriptor(
        [16, 16, 1],
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureDimension::D2,
    );
    let made = census
        .create_texture_reserved(
            &gpu.device,
            "renderer generation",
            ResourceClass::RenderTarget,
            &target,
        )
        .unwrap();
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 1024);
    let buffer = census
        .create_buffer_reserved(
            &gpu.device,
            "renderer generation",
            ResourceClass::Uniform,
            &wgpu::BufferDescriptor {
                label: Some("uniform"),
                size: 64,
                usage: wgpu::BufferUsages::UNIFORM,
                mapped_at_creation: false,
            },
        )
        .unwrap();
    assert_eq!(census.snapshot().get(ResourceClass::Uniform), 64);
    drop((made, buffer));
    assert_eq!(census.snapshot(), CensusSnapshot::default());
}

#[test]
fn a_validation_error_is_the_cause_of_the_refusal() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    let buffer = census.create_buffer(
        &gpu.device,
        "invalid buffer",
        ResourceClass::Uniform,
        &wgpu::BufferDescriptor {
            label: Some("invalid buffer"),
            size: 4,
            usage: wgpu::BufferUsages::empty(),
            mapped_at_creation: false,
        },
    );
    let queries = census.create_query_set(
        &gpu.device,
        "invalid queries",
        &wgpu::QuerySetDescriptor {
            label: Some("invalid queries"),
            ty: wgpu::QueryType::Occlusion,
            count: 0,
        },
    );
    for refusal in [
        buffer.map(drop).unwrap_err(),
        queries.map(drop).unwrap_err(),
    ] {
        let cause = refusal.cause.as_ref().map(ToString::to_string);
        assert!(
            cause
                .as_ref()
                .is_some_and(|cause| cause.contains("validation failed")),
            "{refusal}: {cause:?}"
        );
    }
    assert_eq!(census.snapshot(), CensusSnapshot::default());
}

#[test]
fn census_staging_buffer_counts_at_zero_free_and_releases_on_drop() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    census.set_device_local(crate::census::HEADROOM_BYTES);
    assert_eq!(census.free(), Some(0));
    let descriptor = wgpu::BufferDescriptor {
        label: Some("frame upload staging"),
        size: 256,
        usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: true,
    };
    let staged = census.create_staging_buffer(&gpu.device, "frame upload staging", &descriptor);
    assert_eq!(staged.size(), 256);
    let snapshot = census.snapshot();
    assert_eq!(snapshot.get(ResourceClass::Staging), 256);
    assert_eq!(
        snapshot.owners(),
        &[("frame upload staging".to_owned(), 256)]
    );
    drop(staged);
    assert_eq!(census.snapshot(), CensusSnapshot::default());
}

/// A texture created elsewhere counts the same bytes its descriptor would, mips included.
#[test]
fn a_tracked_texture_counts_what_its_descriptor_would() {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    let census = MemoryCensus::new();
    let descriptor = descriptor(
        [32, 8, 3],
        wgpu::TextureFormat::Rgba16Float,
        4,
        wgpu::TextureDimension::D2,
    );
    let texture = gpu.device.create_texture(&descriptor);
    assert_eq!(texture_bytes(&texture), texture_backing_bytes(&descriptor));
    let tracked = census.track_texture(ResourceClass::Texture, "materials", texture);
    // Mips 32x8, 16x4, 8x2 and 4x1, three layers, 8 bytes a texel.
    assert_eq!(tracked.entry().bytes(), (256 + 64 + 16 + 4) * 3 * 8);
    assert_eq!(
        census.snapshot().get(ResourceClass::Texture),
        tracked.entry().bytes()
    );
    drop(tracked);
    assert_eq!(census.snapshot(), CensusSnapshot::default());
}
