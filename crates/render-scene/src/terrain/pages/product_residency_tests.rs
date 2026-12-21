use super::{product_pages::*, selection::PageKey};
use worldrunner_render_gpu::census::ResourceClass;

fn bc_products() -> Vec<PageProductDescriptor> {
    [
        ("normal", wgpu::TextureFormat::Bc5RgUnorm),
        ("colour", wgpu::TextureFormat::Bc1RgbaUnormSrgb),
        ("height", wgpu::TextureFormat::Bc4RUnorm),
    ]
    .into_iter()
    .map(|(label, format)| {
        PageProductDescriptor::new(
            label,
            format,
            4,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        )
    })
    .collect()
}

fn context(features: wgpu::Features) -> crate::device::GpuContext {
    crate::device::GpuContext::shared_for_test_with_features(features).unwrap()
}

#[test]
fn compressed_products_have_independent_arrays_and_census_sizes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context(wgpu::Features::TEXTURE_COMPRESSION_BC);
    let authority = context.submission().clone();
    let products = bc_products();
    let pages = ProductPages::new(context.device(), &authority, [64, 64], 4, products).unwrap();
    assert_eq!(pages.product_views().len(), 3);
    let expected_formats = [
        wgpu::TextureFormat::Bc5RgUnorm,
        wgpu::TextureFormat::Bc1RgbaUnormSrgb,
        wgpu::TextureFormat::Bc4RUnorm,
    ];
    for (descriptor, expected) in pages.product_descriptors().iter().zip(expected_formats) {
        assert_eq!(descriptor.format(), expected);
        assert_eq!(descriptor.mip_count(), 4);
    }
    let expected_bytes: u64 = expected_formats
        .into_iter()
        .map(|format| {
            let block_bytes = u64::from(format.block_copy_size(None).unwrap());
            (0..4)
                .map(|mip| (64_u64 >> mip).pow(2) / 16 * block_bytes * 4)
                .sum::<u64>()
        })
        .sum();
    assert_eq!(
        authority
            .census()
            .snapshot()
            .get(ResourceClass::TerrainPage),
        expected_bytes
    );
}

#[test]
fn invalid_compressed_products_allocate_nothing_and_report_the_cause() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context(wgpu::Features::empty());
    let authority = context.submission().clone();
    let result = ProductPages::new(context.device(), &authority, [64, 64], 4, bc_products());
    assert!(matches!(
        result,
        Err(ProductPagesError::MissingBcCompression)
    ));
    assert_eq!(
        authority
            .census()
            .snapshot()
            .get(ResourceClass::TerrainPage),
        0
    );

    let result = ProductPages::new(
        context.device(),
        &authority,
        [62, 64],
        4,
        vec![PageProductDescriptor::new(
            "normal",
            wgpu::TextureFormat::Bc5RgUnorm,
            4,
            wgpu::TextureUsages::TEXTURE_BINDING,
        )],
    );
    assert!(matches!(
        result,
        Err(ProductPagesError::ExtentNotBlockAligned { .. })
    ));
    assert_eq!(
        authority
            .census()
            .snapshot()
            .get(ResourceClass::TerrainPage),
        0
    );
}

#[test]
fn slots_reserve_release_and_report_consistent_residency() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context(wgpu::Features::empty());
    let authority = context.submission().clone();
    let product = PageProductDescriptor::new(
        "colour",
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let mut pages =
        ProductPages::new(context.device(), &authority, [8, 8], 4, vec![product]).unwrap();
    let keys = (0..5)
        .map(|depth| PageKey::new(depth, [0, 0]).unwrap())
        .collect::<Vec<_>>();
    for (index, key) in keys[..4].iter().copied().enumerate() {
        assert_eq!(pages.reserve(key), Some(u32::try_from(index).unwrap()));
    }
    assert_eq!(pages.reserve(keys[4]), None);
    pages.release(keys[1]);
    assert_eq!(pages.reserve(keys[4]), Some(1));
    assert_eq!(pages.slot(keys[0]), Some(0));
    assert_eq!(pages.slot(keys[1]), None);
    assert_eq!(pages.slot(keys[4]), Some(1));
    let residents = pages
        .resident()
        .collect::<std::collections::HashMap<_, _>>();
    assert_eq!(residents.len(), 4);
    for (key, slot) in residents {
        assert_eq!(pages.slot(key), Some(slot));
    }
}

#[test]
fn producer_can_write_and_read_a_single_product_slot() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context(wgpu::Features::empty());
    let authority = context.submission().clone();
    let product = PageProductDescriptor::new(
        "colour",
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
    );
    let pages = ProductPages::new(context.device(), &authority, [4, 4], 4, vec![product]).unwrap();
    let color = [21_u8, 42, 84, 255];
    authority.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: pages.product_texture(0),
            mip_level: 0,
            origin: wgpu::Origin3d { x: 0, y: 0, z: 2 },
            aspect: wgpu::TextureAspect::All,
        },
        &color.repeat(16),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16),
            rows_per_image: Some(4),
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );
    let _view = pages.slot_view(0, 2, 0);
    let bytes = read_slot(context.device(), &authority, pages.product_texture(0), 2);
    assert_eq!(&bytes[..4], &color);
}

fn read_slot(
    device: &wgpu::Device,
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    texture: &wgpu::Texture,
    slot: u32,
) -> Vec<u8> {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("product slot readback"),
        size: 784,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut frame = authority.begin(device).unwrap();
    frame.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: slot,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(4),
            },
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );
    let submitted = frame.finish().submit().unwrap();
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submitted.index().unwrap()),
            timeout: None,
        })
        .unwrap();
    super::gpu_tests::read(device, &buffer)
}

fn key(depth: u8) -> PageKey {
    PageKey::new(depth, [0, 0]).unwrap()
}

fn publish(pages: &mut ProductPages, keys: &[PageKey]) {
    let mut stage = pages.begin_stage(keys).unwrap();
    let production = stage.production().to_vec();
    for (key, _) in production {
        stage.mark_produced(key).unwrap();
    }
    pages.commit_stage(stage).unwrap();
}

fn staged_pages(slots: u32) -> (crate::device::GpuContext, ProductPages) {
    let context = context(wgpu::Features::empty());
    let authority = context.submission().clone();
    let product = PageProductDescriptor::new(
        "colour",
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
    );
    let pages =
        ProductPages::new(context.device(), &authority, [4, 4], slots, vec![product]).unwrap();
    (context, pages)
}

#[test]
fn staged_selection_publishes_atomically_and_reuses_retired_slots() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (_, mut pages) = staged_pages(3);
    let a = [key(1), key(2)];
    let b = [key(2), key(3)];
    publish(&mut pages, &a);
    let retired_slot = pages.slot(a[0]).unwrap();
    let kept_slot = pages.slot(a[1]).unwrap();
    let mut stage = pages.begin_stage(&b).unwrap();
    assert_eq!(
        pages.published(),
        &[(a[0], retired_slot), (a[1], kept_slot)]
    );
    assert_eq!(stage.production(), &[(b[1], 2)]);
    stage.mark_produced(b[1]).unwrap();
    pages.commit_stage(stage).unwrap();
    assert_eq!(pages.published(), &[(b[0], kept_slot), (b[1], 2)]);
    assert_eq!(pages.reserve(a[0]), Some(retired_slot));
}

#[test]
fn abandoning_stage_releases_new_slots_without_changing_publication() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (_, mut pages) = staged_pages(3);
    let a = key(1);
    let b = key(2);
    publish(&mut pages, &[a]);
    let published = pages.published().to_vec();
    let stage = pages.begin_stage(&[a, b]).unwrap();
    assert_eq!(
        pages.begin_stage(&[b]).err(),
        Some(ProductPagesError::StageAlreadyOpen)
    );
    assert_eq!(stage.production(), &[(b, 1)]);
    pages.abandon_stage(stage).unwrap();
    assert_eq!(pages.published(), published);
    assert_eq!(pages.reserve(b), Some(1));
}

#[test]
fn commit_requires_every_new_page_to_be_produced() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (_, mut pages) = staged_pages(3);
    let a = key(1);
    let b = key(2);
    publish(&mut pages, &[a]);
    let published = pages.published().to_vec();
    let stage = pages.begin_stage(&[a, b]).unwrap();
    assert_eq!(
        pages.commit_stage(stage),
        Err(ProductPagesError::UnproducedPages)
    );
    assert_eq!(pages.published(), published);
}

#[test]
fn stage_capacity_failure_does_not_reserve_any_slots() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (_, mut pages) = staged_pages(2);
    let a = key(1);
    let b = key(2);
    let c = key(3);
    publish(&mut pages, &[a]);
    assert_eq!(
        pages.begin_stage(&[a, b, c]).err(),
        Some(ProductPagesError::InsufficientSlots)
    );
    assert_eq!(pages.slot(b), None);
    assert_eq!(pages.slot(c), None);
    assert_eq!(pages.reserve(b), Some(1));
}

#[test]
fn kept_page_texture_survives_selection_commit_without_reproduction() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let (context, mut pages) = staged_pages(3);
    let authority = context.submission().clone();
    let kept = key(1);
    let old = key(2);
    let next = key(3);
    publish(&mut pages, &[kept, old]);
    let kept_slot = pages.slot(kept).unwrap();
    let color = [21_u8, 42, 84, 255];
    authority.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: pages.product_texture(0),
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: kept_slot,
            },
            aspect: wgpu::TextureAspect::All,
        },
        &color.repeat(16),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16),
            rows_per_image: Some(4),
        },
        wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
    );
    let mut stage = pages.begin_stage(&[kept, next]).unwrap();
    assert_eq!(stage.production(), &[(next, 2)]);
    stage.mark_produced(next).unwrap();
    pages.commit_stage(stage).unwrap();
    let _view = pages.slot_view(0, kept_slot, 0);
    let bytes = read_slot(
        context.device(),
        &authority,
        pages.product_texture(0),
        kept_slot,
    );
    assert_eq!(&bytes[..4], &color);
}
