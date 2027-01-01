use super::*;

fn declare_texture(
    resources: &GameResources,
    label: &str,
    format: wgpu::TextureFormat,
    size: [u32; 3],
    dimension: wgpu::TextureViewDimension,
    texels: Option<&[u8]>,
) -> GameTexture {
    resources
        .declare_texture(&GameTextureDeclaration {
            label,
            format,
            size,
            dimension,
            mip_levels: 1,
            texels,
        })
        .unwrap()
}

fn write_frame(
    context: &crate::device::GpuContext,
    resources: &GameResources,
    writes: &[(GameTexture, GameTextureRegion, Vec<u8>)],
) {
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let mut prepare = PrepareContext::new(context.device(), encoder)?;
            for (texture, region, bytes) in writes {
                resources.write_texture(&mut prepare, *texture, *region, bytes)?;
            }
            prepare.finish();
            resources.record_work(encoder)?;
            Ok::<_, FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
}

fn read_level(
    context: &crate::device::GpuContext,
    resources: &GameResources,
    texture: GameTexture,
    dimensions: [u32; 2],
    layer: u32,
) -> Vec<u8> {
    let ticket = resources
        .read_back_texture(texture, GameLevel { layer, mip: 0 })
        .unwrap();
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            resources.record_work(encoder)?;
            Ok::<_, FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    context
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let image = if let Some(image) = resources.take_read_back(ticket).unwrap() {
        image
    } else {
        context
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        resources.take_read_back(ticket).unwrap().unwrap()
    };
    assert_eq!(image.size, dimensions);
    image.bytes
}

fn region(size: [u32; 3]) -> GameTextureRegion {
    GameTextureRegion {
        mip: 0,
        origin: [0, 0, 0],
        size,
    }
}

#[test]
fn writes_3d_rg32_uint_with_unaligned_rows_and_multiple_slices() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let size = [37, 3, 4];
    let expected: Vec<u8> = (0..size.iter().product::<u32>() * 8)
        .map(|value| (value % 239) as u8)
        .collect();
    let texture = declare_texture(
        &resources,
        "3d integer upload",
        wgpu::TextureFormat::Rg32Uint,
        size,
        wgpu::TextureViewDimension::D3,
        None,
    );
    write_frame(
        &context,
        &resources,
        &[(texture, region(size), expected.clone())],
    );
    let slice_bytes = (size[0] * size[1] * 8) as usize;
    for layer in 0..size[2] {
        let start = layer as usize * slice_bytes;
        assert_eq!(
            read_level(&context, &resources, texture, [size[0], size[1]], layer),
            expected[start..start + slice_bytes]
        );
    }
}

#[test]
fn writes_2d_r32_uint_with_rows_not_multiple_of_copy_alignment() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let size = [67, 5, 1];
    let expected: Vec<u8> = (0..size[0] * size[1] * 4)
        .map(|value| (value % 251) as u8)
        .collect();
    let texture = declare_texture(
        &resources,
        "2d integer upload",
        wgpu::TextureFormat::R32Uint,
        size,
        wgpu::TextureViewDimension::D2,
        None,
    );
    write_frame(
        &context,
        &resources,
        &[(texture, region(size), expected.clone())],
    );
    assert_eq!(
        read_level(&context, &resources, texture, [size[0], size[1]], 0),
        expected
    );
}

#[test]
fn writes_each_layer_of_a_2d_array_texture() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let size = [7, 2, 3];
    let expected: Vec<u8> = (0..size[0] * size[1] * size[2] * 4)
        .map(|value| (value % 233) as u8)
        .collect();
    let texture = declare_texture(
        &resources,
        "2d array integer upload",
        wgpu::TextureFormat::R32Uint,
        size,
        wgpu::TextureViewDimension::D2Array,
        None,
    );
    write_frame(
        &context,
        &resources,
        &[(texture, region(size), expected.clone())],
    );
    let layer_bytes = (size[0] * size[1] * 4) as usize;
    for layer in 0..size[2] {
        let start = layer as usize * layer_bytes;
        assert_eq!(
            read_level(&context, &resources, texture, [size[0], size[1]], layer),
            expected[start..start + layer_bytes]
        );
    }
}

#[test]
fn subregion_write_preserves_texels_outside_the_region() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let size = [9, 4, 1];
    let initial = vec![3; (size[0] * size[1] * 4) as usize];
    let texture = declare_texture(
        &resources,
        "subregion",
        wgpu::TextureFormat::R32Uint,
        size,
        wgpu::TextureViewDimension::D2,
        Some(&initial),
    );
    let patch = vec![91; 3 * 2 * 4];
    let region = GameTextureRegion {
        mip: 0,
        origin: [2, 1, 0],
        size: [3, 2, 1],
    };
    write_frame(&context, &resources, &[(texture, region, patch)]);
    let got = read_level(&context, &resources, texture, [size[0], size[1]], 0);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let offset = ((y * size[0] + x) * 4) as usize;
            let expected = if (2..5).contains(&x) && (1..3).contains(&y) {
                91
            } else {
                3
            };
            assert_eq!(&got[offset..offset + 4], &[expected; 4]);
        }
    }
}

#[test]
fn later_writes_win_within_and_between_frames() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let size = [11, 2, 1];
    let texture = declare_texture(
        &resources,
        "successive writes",
        wgpu::TextureFormat::R32Uint,
        size,
        wgpu::TextureViewDimension::D2,
        None,
    );
    let whole = region(size);
    write_frame(&context, &resources, &[(texture, whole, vec![1; 88])]);
    write_frame(
        &context,
        &resources,
        &[(texture, whole, vec![2; 88]), (texture, whole, vec![7; 88])],
    );
    assert_eq!(
        read_level(&context, &resources, texture, [size[0], size[1]], 0),
        vec![7; 88]
    );
}

#[test]
fn four_byte_buffer_upload_before_rg32_texture_upload_is_aligned() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let buffer = resources
        .declare_buffer(&GameBufferDeclaration {
            label: "preceding buffer",
            usage: GameBufferUsage::Uniform,
            contents: &[0; 4],
        })
        .unwrap();
    let size = [3, 2, 1];
    let texture = declare_texture(
        &resources,
        "aligned 8-byte texels",
        wgpu::TextureFormat::Rg32Uint,
        size,
        wgpu::TextureViewDimension::D2,
        None,
    );
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let mut prepare = PrepareContext::new(context.device(), encoder)?;
            resources.write(&mut prepare, buffer, 0, &[4, 3, 2, 1])?;
            resources.write_texture(&mut prepare, texture, region(size), &[8; 48])?;
            prepare.finish();
            resources.record_work(encoder)?;
            Ok::<_, FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    assert_eq!(&resources.read_buffer(buffer).unwrap()[..4], &[4, 3, 2, 1]);
    assert_eq!(
        read_level(&context, &resources, texture, [size[0], size[1]], 0),
        vec![8; 48]
    );
}

#[test]
fn cancelled_frame_does_not_write_texture() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let size = [5, 2, 1];
    let initial = vec![6; 40];
    let texture = declare_texture(
        &resources,
        "cancelled write",
        wgpu::TextureFormat::R32Uint,
        size,
        wgpu::TextureViewDimension::D2,
        Some(&initial),
    );
    let cancelled = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let mut prepare = PrepareContext::new(context.device(), encoder)?;
            resources
                .write_texture(&mut prepare, texture, region(size), &[9; 40])
                .unwrap();
            prepare.finish();
            Err::<(), _>(FrameError::FeaturePreparation {
                feature: "cancel test",
                reason: "cancel".into(),
            })
        });
    assert!(cancelled.is_err());
    assert_eq!(
        read_level(&context, &resources, texture, [size[0], size[1]], 0),
        initial
    );
}

/// Attempts every write, given as a byte count, in one frame and returns the refusals after
/// checking that none of them staged an upload.
fn refusals(
    context: &crate::device::GpuContext,
    resources: &GameResources,
    writes: &[(GameTexture, GameTextureRegion, usize)],
) -> Vec<GameResourceError> {
    let mut refused = Vec::new();
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let mut prepare = PrepareContext::new(context.device(), encoder)?;
            let uploads = context.submission().upload_staging().uploads;
            for (texture, region, len) in writes {
                let bytes = vec![0; *len];
                let result = resources.write_texture(&mut prepare, *texture, *region, &bytes);
                refused.push(result.unwrap_err());
            }
            assert_eq!(context.submission().upload_staging().uploads, uploads);
            prepare.finish();
            Ok::<_, FrameError>(())
        })
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    refused
}

fn assert_texture_write_refusals(refused: &[GameResourceError], label: &str) {
    for error in refused {
        assert!(
            matches!(error, GameResourceError::TextureWrite { label: named, .. } if named == label),
            "{error:?}"
        );
    }
}

#[test]
fn refused_regions_and_byte_counts_leave_staging_and_texture_untouched() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let size = [4, 3, 1];
    let initial = vec![5; 48];
    let texture = declare_texture(
        &resources,
        "refused writes",
        wgpu::TextureFormat::R32Uint,
        size,
        wgpu::TextureViewDimension::D2,
        Some(&initial),
    );
    let missing_mip = GameTextureRegion {
        mip: 1,
        ..region([1, 1, 1])
    };
    let past_the_edge = GameTextureRegion {
        origin: [3, 0, 0],
        ..region([2, 1, 1])
    };
    let refused = refusals(
        &context,
        &resources,
        &[
            (texture, missing_mip, 4),
            (texture, past_the_edge, 8),
            (texture, region([0, 1, 1]), 0),
            (texture, region(size), 4),
        ],
    );
    assert_texture_write_refusals(&refused, "refused writes");
    assert_eq!(
        read_level(&context, &resources, texture, [size[0], size[1]], 0),
        initial
    );
}

#[test]
fn foreign_depth_and_compressed_textures_refuse_writes() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let other = GameResources::for_context(&context);
    let size = [4, 4, 1];
    let declare = |store: &GameResources, label: &str, format| {
        let dimension = wgpu::TextureViewDimension::D2;
        declare_texture(store, label, format, size, dimension, None)
    };
    let foreign = declare(&other, "foreign", wgpu::TextureFormat::R32Uint);
    assert_eq!(
        refusals(&context, &resources, &[(foreign, region(size), 64)]),
        [GameResourceError::Foreign("game texture")]
    );
    for (label, format, len) in [
        ("depth refusal", wgpu::TextureFormat::Depth24Plus, 64),
        ("compressed refusal", wgpu::TextureFormat::Bc1RgbaUnorm, 8),
    ] {
        let texture = declare(&resources, label, format);
        let refused = refusals(&context, &resources, &[(texture, region(size), len)]);
        assert_texture_write_refusals(&refused, label);
    }
}

#[test]
fn a_single_row_write_arrives() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = crate::device::GpuContext::shared_for_test().unwrap();
    let resources = GameResources::for_context(&context);
    let texture = declare_texture(
        &resources,
        "single row",
        wgpu::TextureFormat::R32Uint,
        [5, 2, 1],
        wgpu::TextureViewDimension::D2,
        Some(&[0; 40]),
    );
    let row = GameTextureRegion {
        origin: [1, 1, 0],
        ..region([3, 1, 1])
    };
    let bytes: Vec<u8> = [7_u32, 8, 9]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    write_frame(&context, &resources, &[(texture, row, bytes.clone())]);
    let mut expected = vec![0; 40];
    expected[24..36].copy_from_slice(&bytes);
    assert_eq!(
        read_level(&context, &resources, texture, [5, 2], 0),
        expected
    );
}
