//! GPU tests for the integer 2D passes. All expectations are hand computed
//! from the spec; the reference file is read through `serde_json` and run
//! case by case.
use crate::{Integer2dError, Layer, LayerCompositePass, Sprite, SpriteMode, SpriteStampPass};
use serde_json::Value;
use wgpu::util::DeviceExt;

const FULL_CLIP: [i32; 4] = [-1_000, -1_000, 1_000, 1_000];

fn words_to_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn buffer(device: &wgpu::Device, words: &[u32], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    let bytes = if words.is_empty() {
        0u32.to_le_bytes().to_vec()
    } else {
        words_to_bytes(words)
    };
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("integer 2d test buffer"),
        contents: &bytes,
        usage,
    })
}

fn storage(device: &wgpu::Device, words: &[u32]) -> wgpu::Buffer {
    buffer(
        device,
        words,
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
    )
}

fn read_words(device: &wgpu::Device, queue: &wgpu::Queue, buffer: &wgpu::Buffer) -> Vec<u32> {
    let mut capture = crate::BufferReadback::new(device, buffer.size(), buffer.size()).unwrap();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    capture.encode(&mut encoder, buffer).unwrap();
    let submission = queue.submit([encoder.finish()]);
    capture
        .read_encoded(device, Some(submission))
        .unwrap()
        .chunks_exact(4)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()))
        .collect()
}

fn run_stamp(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    source: &[u32],
    initial: &[u32],
    extent: [u32; 2],
    sprites: &[Sprite],
) -> Result<Vec<u32>, Integer2dError> {
    let source = storage(device, source);
    let mut destination_words = initial.to_vec();
    destination_words.resize(
        destination_words
            .len()
            .max(usize::try_from(extent[0]).unwrap() * usize::try_from(extent[1]).unwrap()),
        0,
    );
    let destination = storage(device, &destination_words);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    SpriteStampPass::new(device).stamp(
        device,
        &mut encoder,
        &source,
        &destination,
        extent,
        sprites,
    )?;
    queue.submit([encoder.finish()]);
    let read = read_words(device, queue, &destination);
    Ok(read)
}

fn output_texture(device: &wgpu::Device, extent: [u32; 2]) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("integer 2d layer output"),
        size: wgpu::Extent3d {
            width: extent[0],
            height: extent[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn run_layers(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    source: &[u32],
    extent: [u32; 2],
    layers: &[Layer],
    flip: bool,
) -> Result<Vec<u8>, Integer2dError> {
    let pixels = storage(device, source);
    let texture = output_texture(device, extent);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    LayerCompositePass::new(device).compose(
        device,
        &mut encoder,
        &pixels,
        &texture,
        layers,
        flip,
    )?;
    queue.submit([encoder.finish()]);
    let mut readback = crate::Readback::new(
        device,
        crate::FrameConfig::new(extent, wgpu::TextureFormat::Rgba8Unorm, 1),
        1_000_000,
    )
    .unwrap();
    Ok(readback
        .read(device, &crate::test_authority(queue), &texture)
        .unwrap())
}

#[test]
fn sprite_stamp_shader_validates() {
    for shader in [
        include_str!("sprite_stamp.wgsl"),
        include_str!("layer_composite.wgsl"),
    ] {
        let module = naga::front::wgsl::parse_str(shader).unwrap();
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }
}

#[test]
fn opaque_writes_all_32_bits_and_keeps_unwritten_pixels() {
    let (device, queue) = crate::gpu_tests::gpu();
    let got = run_stamp(
        &device,
        &queue,
        &[0x1122_3344, 0x5566_7788],
        &[0xAAAA_AAAA; 4],
        [2, 2],
        &[Sprite::opaque(0, 2, [2, 1], [0, 0], FULL_CLIP)],
    )
    .unwrap();
    assert_eq!(got, [0x1122_3344, 0x5566_7788, 0xAAAA_AAAA, 0xAAAA_AAAA]);
}

#[test]
fn sprite_stamp_preserves_storage_after_last_destination_pixel() {
    let (device, queue) = crate::gpu_tests::gpu();
    let got = run_stamp(
        &device,
        &queue,
        &[7],
        &[0, 0xDEAD_BEEF, 0xCAFE_BABE],
        [1, 1],
        &[Sprite::opaque(0, 1, [1, 1], [0, 0], FULL_CLIP)],
    )
    .unwrap();
    assert_eq!(got, [7, 0xDEAD_BEEF, 0xCAFE_BABE]);
}

#[test]
fn colour_key_skips_exact_word_and_zeroes_low_byte_of_others() {
    let (device, queue) = crate::gpu_tests::gpu();
    let got = run_stamp(
        &device,
        &queue,
        &[0x1122_3344, 0x1122_33FF],
        &[0xBBBB_BBBB; 2],
        [2, 1],
        &[Sprite::colour_key(
            0,
            2,
            [2, 1],
            [0, 0],
            FULL_CLIP,
            0x1122_3344,
        )],
    )
    .unwrap();
    assert_eq!(got, [0xBBBB_BBBB, 0x1122_3300]);
}

#[test]
fn palette_uses_low_byte_index_and_skips_key_index_before_lookup() {
    let (device, queue) = crate::gpu_tests::gpu();
    // Palette at word 4: index 1 -> word 5 and index 2 -> word 6.
    // The key index 2 must be skipped even though a palette entry exists.
    let mut source = vec![0u32; 260];
    source[..4].copy_from_slice(&[1, 2, 1, 9]);
    source[5] = 0x1122_3344;
    source[6] = 0x5566_7788;
    let got = run_stamp(
        &device,
        &queue,
        &source,
        &[0xDDDD_DDDD; 2],
        [2, 1],
        &[Sprite::palette(0, 2, [2, 1], [0, 0], FULL_CLIP, Some(2), 4)],
    )
    .unwrap();
    assert_eq!(got, [0x1122_3300, 0xDDDD_DDDD]);
    let got = run_stamp(
        &device,
        &queue,
        &source,
        &[0xDDDD_DDDD; 2],
        [2, 1],
        &[Sprite::palette(0, 2, [2, 1], [0, 0], FULL_CLIP, None, 4)],
    )
    .unwrap();
    assert_eq!(got, [0x1122_3300, 0x5566_7700]);
}

#[test]
fn later_sprites_win_and_skipped_pixels_keep_previous_contents() {
    let (device, queue) = crate::gpu_tests::gpu();
    let got = run_stamp(
        &device,
        &queue,
        &[0x1111_1111, 0x2222_2222],
        &[0xEEEE_EEEE],
        [1, 1],
        &[
            Sprite::opaque(0, 1, [1, 1], [0, 0], FULL_CLIP),
            Sprite::colour_key(1, 1, [1, 1], [0, 0], FULL_CLIP, 0x2222_2222),
        ],
    )
    .unwrap();
    assert_eq!(got, [0x1111_1111]);
    let got = run_stamp(
        &device,
        &queue,
        &[0x1111_1111, 0x2222_2222],
        &[0xEEEE_EEEE],
        [1, 1],
        &[
            Sprite::opaque(0, 1, [1, 1], [0, 0], FULL_CLIP),
            Sprite::opaque(1, 1, [1, 1], [0, 0], FULL_CLIP),
        ],
    )
    .unwrap();
    assert_eq!(got, [0x2222_2222]);
}

#[test]
fn clipping_on_each_side_hides_without_shifting() {
    let (device, queue) = crate::gpu_tests::gpu();
    let source = [1_u32, 2, 3, 4, 5, 6, 7, 8, 9];
    // A 3x3 sprite at the origin, clipped to a single column or row each
    // time; the source pixel under the clip must still be the matching one.
    let cases = [
        ([0, 0, 1, 10], vec![1, 0, 0, 4, 0, 0, 7, 0, 0]),
        ([1, 0, 10, 10], vec![0, 2, 3, 0, 5, 6, 0, 8, 9]),
        ([0, 0, 10, 1], vec![1, 2, 3, 0, 0, 0, 0, 0, 0]),
        ([0, 1, 10, 10], vec![0, 0, 0, 4, 5, 6, 7, 8, 9]),
    ];
    for (clip, expected) in cases {
        let got = run_stamp(
            &device,
            &queue,
            &source,
            &[0; 9],
            [3, 3],
            &[Sprite::opaque(0, 3, [3, 3], [0, 0], clip)],
        )
        .unwrap();
        assert_eq!(got, expected, "clip {clip:?}");
    }
}

#[test]
fn negative_origin_draws_the_overlapping_part() {
    let (device, queue) = crate::gpu_tests::gpu();
    let got = run_stamp(
        &device,
        &queue,
        &[1, 2, 3, 4],
        &[0; 4],
        [2, 2],
        &[Sprite::opaque(0, 2, [2, 2], [-1, -1], FULL_CLIP)],
    )
    .unwrap();
    assert_eq!(got, [4, 0, 0, 0]);
}

#[test]
fn empty_list_and_offscreen_sprite_draw_nothing() {
    let (device, queue) = crate::gpu_tests::gpu();
    assert_eq!(
        run_stamp(&device, &queue, &[1], &[0x5555_5555], [1, 1], &[]).unwrap(),
        [0x5555_5555]
    );
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &[1],
            &[0x5555_5555],
            [1, 1],
            &[Sprite::opaque(
                0,
                1,
                [1, 1],
                [i32::MIN, i32::MAX],
                FULL_CLIP
            )],
        )
        .unwrap(),
        [0x5555_5555]
    );
}

#[test]
fn rgba8_storage_preserves_every_integer_channel_value() {
    let (device, queue) = crate::gpu_tests::gpu();
    let source: Vec<u32> = (0..=255)
        .map(|v| (v << 24) | (v << 16) | (v << 8) | v)
        .collect();
    let got = run_layers(
        &device,
        &queue,
        &source,
        [256, 1],
        &[Layer::Image {
            first: 0,
            size: [256, 1],
            clip: [0, 0, 256, 1],
            low_byte_is_alpha: true,
            opacity: 255,
        }],
        false,
    )
    .unwrap();
    for (value, pixel) in got.chunks_exact(4).enumerate() {
        assert_eq!(
            pixel,
            [u8::try_from(value).unwrap(); 4],
            "channel value {value}"
        );
    }
}

#[test]
fn sprite_and_layer_passes_share_one_encoder_submission() {
    let (device, queue) = crate::gpu_tests::gpu();
    let source = storage(&device, &[0xC864_32FF]);
    let destination = storage(&device, &[0]);
    let texture = output_texture(&device, [1, 1]);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    SpriteStampPass::new(&device)
        .stamp(
            &device,
            &mut encoder,
            &source,
            &destination,
            [1, 1],
            &[Sprite::opaque(0, 1, [1, 1], [0, 0], [0, 0, 1, 1])],
        )
        .unwrap();
    LayerCompositePass::new(&device)
        .compose(
            &device,
            &mut encoder,
            &destination,
            &texture,
            &[Layer::Image {
                first: 0,
                size: [1, 1],
                clip: [0, 0, 1, 1],
                low_byte_is_alpha: false,
                opacity: 255,
            }],
            false,
        )
        .unwrap();
    queue.submit([encoder.finish()]);
    let mut readback = crate::Readback::new(
        &device,
        crate::FrameConfig::new([1, 1], wgpu::TextureFormat::Rgba8Unorm, 1),
        1_000_000,
    )
    .unwrap();
    let result = readback
        .read(&device, &crate::test_authority(&queue), &texture)
        .unwrap();
    assert_eq!(result, [200, 100, 50, 255]);
}

#[test]
fn empty_layer_list_produces_opaque_black() {
    let (device, queue) = crate::gpu_tests::gpu();
    assert_eq!(
        run_layers(&device, &queue, &[], [2, 1], &[], false).unwrap(),
        [0, 0, 0, 255, 0, 0, 0, 255]
    );
}

#[test]
fn solid_colour_truncates_both_divisions() {
    let (device, queue) = crate::gpu_tests::gpu();
    // weight = 255 * 128 / 255 = 128; channel = (200*128 + 0*127) / 255 = 100.
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[],
            [1, 1],
            &[Layer::Colour {
                rgb: [200, 100, 50],
                opacity: 128
            }],
            false,
        )
        .unwrap(),
        [100, 50, 25, 255]
    );
}

#[test]
fn image_without_alpha_flag_uses_opaque_source_alpha() {
    let (device, queue) = crate::gpu_tests::gpu();
    // weight = 255 * 128 / 255 = 128; alpha = (255*128 + 255*127)/255 = 255.
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[0xC864_3210],
            [1, 1],
            &[Layer::Image {
                first: 0,
                size: [1, 1],
                clip: FULL_CLIP,
                low_byte_is_alpha: false,
                opacity: 128,
            }],
            false,
        )
        .unwrap(),
        [100, 50, 25, 255]
    );
}

#[test]
fn image_with_alpha_flag_applies_source_alpha_and_truncates_weight() {
    let (device, queue) = crate::gpu_tests::gpu();
    // weight = 100 * 128 / 255 = 50; r = 200*50/255 = 39; alpha = (100*50 + 255*205)/255 = 224.
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[0xC864_3264],
            [1, 1],
            &[Layer::Image {
                first: 0,
                size: [1, 1],
                clip: FULL_CLIP,
                low_byte_is_alpha: true,
                opacity: 128,
            }],
            false,
        )
        .unwrap(),
        [39, 19, 9, 224]
    );
}

#[test]
fn opacity_zero_and_clip_leave_pixels_unchanged() {
    let (device, queue) = crate::gpu_tests::gpu();
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[0xFF00_00FF],
            [1, 1],
            &[Layer::Image {
                first: 0,
                size: [1, 1],
                clip: FULL_CLIP,
                low_byte_is_alpha: true,
                opacity: 0,
            }],
            false,
        )
        .unwrap(),
        [0, 0, 0, 255]
    );
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[0xFF00_00FF],
            [1, 1],
            &[Layer::Image {
                first: 0,
                size: [1, 1],
                clip: [1, 0, 2, 1],
                low_byte_is_alpha: true,
                opacity: 255,
            }],
            false,
        )
        .unwrap(),
        [0, 0, 0, 255]
    );
}

#[test]
fn vertical_flip_swaps_rows() {
    let (device, queue) = crate::gpu_tests::gpu();
    let layer = Layer::Image {
        first: 0,
        size: [1, 2],
        clip: FULL_CLIP,
        low_byte_is_alpha: false,
        opacity: 255,
    };
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[0xFF00_00FF, 0x00FF_0000],
            [1, 2],
            &[layer],
            false
        )
        .unwrap(),
        [255, 0, 0, 255, 0, 255, 0, 255]
    );
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[0xFF00_00FF, 0x00FF_0000],
            [1, 2],
            &[layer],
            true
        )
        .unwrap(),
        [0, 255, 0, 255, 255, 0, 0, 255]
    );
}

#[test]
fn stamp_rejections() {
    let (device, queue) = crate::gpu_tests::gpu();
    let good = Sprite::opaque(0, 1, [1, 1], [0, 0], FULL_CLIP);
    assert_eq!(
        run_stamp(&device, &queue, &[1], &[0], [0, 1], &[good]),
        Err(Integer2dError::EmptyExtent { extent: [0, 1] })
    );
    {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let source = storage(&device, &[1]);
        let destination = storage(&device, &[0]);
        assert_eq!(
            SpriteStampPass::new(&device).stamp(
                &device,
                &mut encoder,
                &source,
                &destination,
                [2, 1],
                &[good]
            ),
            Err(Integer2dError::DestinationSize { size: 4 })
        );
    }
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &[1],
            &[0],
            [1, 1],
            &[Sprite::opaque(0, 1, [0, 1], [0, 0], FULL_CLIP)],
        ),
        Err(Integer2dError::EmptySprite { index: 0 })
    );
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &[1, 2],
            &[0],
            [1, 1],
            &[Sprite::opaque(0, 1, [2, 1], [0, 0], FULL_CLIP)],
        ),
        Err(Integer2dError::Stride {
            index: 0,
            stride: 1,
            width: 2
        })
    );
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &[1],
            &[0],
            [1, 1],
            &[Sprite::opaque(1, 1, [1, 1], [0, 0], FULL_CLIP)],
        ),
        Err(Integer2dError::SourceOutside { index: 0 })
    );
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &[1],
            &[0],
            [1, 1],
            &[Sprite::opaque(0, 1, [1, 1], [0, 0], [1, 0, 0, 1])],
        ),
        Err(Integer2dError::InvertedClip { index: 0 })
    );
}

#[test]
fn stamp_rejects_bad_palettes_and_oversized_work() {
    let (device, queue) = crate::gpu_tests::gpu();
    let good = Sprite::opaque(0, 1, [1, 1], [0, 0], FULL_CLIP);
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &[1],
            &[0],
            [1, 1],
            &[Sprite::palette(0, 1, [1, 1], [0, 0], FULL_CLIP, None, 1)],
        ),
        Err(Integer2dError::PaletteOutside { index: 0 })
    );
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &[1],
            &[0],
            [1, 1],
            &[Sprite {
                mode: SpriteMode::ColourKey(1),
                ..good
            }],
        ),
        Ok(vec![0])
    );
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &[1],
            &[0],
            [1, 1],
            &[Sprite {
                mode: SpriteMode::Palette {
                    key: Some(1),
                    first: 0
                },
                ..good
            }],
        ),
        Err(Integer2dError::PaletteOutside { index: 0 })
    );
    assert_eq!(
        run_stamp(&device, &queue, &[1], &[0], [1, 1], &vec![good; 1_025]),
        Err(Integer2dError::TooManySprites { limit: 1_024 })
    );
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &[1],
            &[0],
            [1, 1],
            &[Sprite::opaque(0, 4097, [4097, 4097], [0, 0], FULL_CLIP)],
        ),
        Err(Integer2dError::TooMuchWork { limit: 16_777_216 })
    );
}

#[test]
fn stamp_rejects_dispatches_over_device_workgroup_limit() {
    let (device, _queue) = crate::gpu_tests::gpu();
    let extent = [
        device.limits().max_compute_workgroups_per_dimension * 16 + 1,
        1,
    ];
    let source = storage(&device, &[1]);
    let destination = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("oversized dispatch destination"),
        size: u64::from(extent[0]) * 4,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    assert!(matches!(
        SpriteStampPass::new(&device).stamp(
            &device,
            &mut encoder,
            &source,
            &destination,
            extent,
            &[]
        ),
        Err(Integer2dError::DispatchLimit { .. })
    ));
}

#[test]
fn stamp_rejections_use_buffer_usages_and_identity() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let source = buffer(&device, &[1], wgpu::BufferUsages::COPY_DST);
    let destination = storage(&device, &[0]);
    assert_eq!(
        SpriteStampPass::new(&device).stamp(
            &device,
            &mut encoder,
            &source,
            &destination,
            [1, 1],
            &[]
        ),
        Err(Integer2dError::SourceUsage)
    );
    let source = storage(&device, &[1]);
    let destination = buffer(&device, &[0], wgpu::BufferUsages::COPY_DST);
    assert_eq!(
        SpriteStampPass::new(&device).stamp(
            &device,
            &mut encoder,
            &source,
            &destination,
            [1, 1],
            &[]
        ),
        Err(Integer2dError::DestinationUsage)
    );
    let shared = storage(&device, &[0]);
    let cloned_handle = shared.clone();
    assert_eq!(
        SpriteStampPass::new(&device).stamp(
            &device,
            &mut encoder,
            &shared,
            &cloned_handle,
            [1, 1],
            &[]
        ),
        Err(Integer2dError::SameBuffer)
    );
    let _ = &queue;
}

#[test]
fn layer_rejects_an_empty_destination() {
    let (device, queue) = crate::gpu_tests::gpu();
    let image = Layer::Image {
        first: 0,
        size: [1, 1],
        clip: FULL_CLIP,
        low_byte_is_alpha: false,
        opacity: 255,
    };
    // wgpu refuses a zero-sized texture, and the test device aborts on an
    // error no scope catches.
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = run_layers(&device, &queue, &[1], [0, 1], &[image], false);
    assert!(pollster::block_on(scope.pop()).is_some());
    assert_eq!(result, Err(Integer2dError::EmptyExtent { extent: [0, 1] }));
}

#[test]
fn layer_rejections() {
    let (device, queue) = crate::gpu_tests::gpu();
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[1],
            [1, 1],
            &[Layer::Image {
                first: 1,
                size: [1, 1],
                clip: FULL_CLIP,
                low_byte_is_alpha: false,
                opacity: 255
            }],
            false
        ),
        Err(Integer2dError::ImageOutside { index: 0 })
    );
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[1],
            [1, 1],
            &[Layer::Image {
                first: 0,
                size: [1, 1],
                clip: [1, 0, 0, 1],
                low_byte_is_alpha: false,
                opacity: 255
            }],
            false,
        ),
        Err(Integer2dError::LayerClip { index: 0 })
    );
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[1],
            [1, 1],
            &[Layer::Image {
                first: 0,
                size: [0, 1],
                clip: FULL_CLIP,
                low_byte_is_alpha: false,
                opacity: 255
            }],
            false,
        ),
        Err(Integer2dError::EmptyImage { index: 0 })
    );
}

#[test]
fn layer_count_limit_and_shared_source_words() {
    let (device, queue) = crate::gpu_tests::gpu();
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[1],
            [1, 1],
            &vec![
                Layer::Colour {
                    rgb: [0, 0, 0],
                    opacity: 0
                };
                8_193
            ],
            false,
        ),
        Err(Integer2dError::TooManyLayers { limit: 8_192 })
    );
    let shared = Layer::Image {
        first: 0,
        size: [1025, 512],
        clip: FULL_CLIP,
        low_byte_is_alpha: false,
        opacity: 255,
    };
    assert!(
        run_layers(
            &device,
            &queue,
            &vec![1; 525_000],
            [1, 1],
            &[shared; 3],
            false
        )
        .is_ok()
    );
}

#[test]
fn solid_layers_accept_a_one_word_pixel_buffer() {
    let (device, queue) = crate::gpu_tests::gpu();
    assert_eq!(
        run_layers(
            &device,
            &queue,
            &[0],
            [1, 1],
            &[Layer::Colour {
                rgb: [20, 30, 40],
                opacity: 255
            }],
            false
        )
        .unwrap(),
        [20, 30, 40, 255]
    );
}

#[test]
fn layer_rejections_use_pixel_usage_and_destination() {
    let (device, _queue) = crate::gpu_tests::gpu();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let pixels = buffer(&device, &[1], wgpu::BufferUsages::COPY_DST);
    let texture = output_texture(&device, [1, 1]);
    assert_eq!(
        LayerCompositePass::new(&device).compose(
            &device,
            &mut encoder,
            &pixels,
            &texture,
            &[],
            false
        ),
        Err(Integer2dError::PixelUsage)
    );
    let empty_pixels = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("empty"),
        size: 0,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    assert_eq!(
        LayerCompositePass::new(&device).compose(
            &device,
            &mut encoder,
            &empty_pixels,
            &texture,
            &[],
            false
        ),
        Err(Integer2dError::EmptyPixelBuffer)
    );
    let pixels = storage(&device, &[1]);
    let no_storage = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("no storage usage"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    assert_eq!(
        LayerCompositePass::new(&device).compose(
            &device,
            &mut encoder,
            &pixels,
            &no_storage,
            &[],
            false
        ),
        Err(Integer2dError::DestinationTextureUsage)
    );
    let wrong = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("wrong format"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING,
        view_formats: &[],
    });
    assert_eq!(
        LayerCompositePass::new(&device).compose(
            &device,
            &mut encoder,
            &pixels,
            &wrong,
            &[],
            false
        ),
        Err(Integer2dError::DestinationFormat {
            actual: wgpu::TextureFormat::Rgba16Float
        })
    );
}

fn reference() -> Value {
    serde_json::from_str(include_str!("../tests/data/engine-2d-reference.json")).unwrap()
}

fn word(value: &Value) -> u32 {
    u32::try_from(value.as_u64().unwrap()).unwrap()
}

fn byte(value: &Value) -> u8 {
    u8::try_from(value.as_u64().unwrap()).unwrap()
}

fn words(value: &Value) -> Vec<u32> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|word| u32::try_from(word.as_u64().unwrap()).unwrap())
        .collect()
}

fn pairs(value: &Value) -> Vec<i32> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|number| i32::try_from(number.as_i64().unwrap()).unwrap())
        .collect()
}

fn extent(value: &Value) -> [u32; 2] {
    let parts: Vec<u32> = value.as_array().unwrap().iter().map(word).collect();
    [parts[0], parts[1]]
}

fn sprite_from_json(value: &Value) -> Sprite {
    let clip_array = pairs(&value["clip"]);
    let clip = [clip_array[0], clip_array[1], clip_array[2], clip_array[3]];
    let origin_array = pairs(&value["origin"]);
    let origin = [origin_array[0], origin_array[1]];
    let size = extent(&value["size"]);
    let mode = match value["mode"].as_str().unwrap() {
        "opaque" => SpriteMode::Opaque,
        "key" => SpriteMode::ColourKey(word(&value["key"])),
        "palette" => SpriteMode::Palette {
            key: value["key"].as_u64().map(|key| u8::try_from(key).unwrap()),
            first: word(&value["palette"]),
        },
        other => panic!("unknown mode {other}"),
    };
    Sprite {
        first: word(&value["first"]),
        stride: word(&value["stride"]),
        size,
        origin,
        clip,
        mode,
    }
}

fn layer_from_json(value: &Value) -> Layer {
    match value["type"].as_str().unwrap() {
        "image" => {
            let clip_array = pairs(&value["clip"]);
            Layer::Image {
                first: word(&value["first"]),
                size: extent(&value["size"]),
                clip: [clip_array[0], clip_array[1], clip_array[2], clip_array[3]],
                low_byte_is_alpha: value["alpha"].as_bool().unwrap(),
                opacity: byte(&value["opacity"]),
            }
        }
        "colour" => {
            let rgb: Vec<u8> = value["rgb"].as_array().unwrap().iter().map(byte).collect();
            Layer::Colour {
                rgb: [rgb[0], rgb[1], rgb[2]],
                opacity: byte(&value["opacity"]),
            }
        }
        other => panic!("unknown layer type {other}"),
    }
}

#[test]
fn reference_sprite_cases() {
    let (device, queue) = crate::gpu_tests::gpu();
    for (index, case) in reference()["sprites"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let sprites: Vec<Sprite> = case["sprites"]
            .as_array()
            .unwrap()
            .iter()
            .map(sprite_from_json)
            .collect();
        let got = run_stamp(
            &device,
            &queue,
            &words(&case["source"]),
            &words(&case["destination"]),
            extent(&case["extent"]),
            &sprites,
        )
        .unwrap();
        assert_eq!(got, words(&case["expected"]), "sprite case {index}");
    }
}

#[test]
fn reference_layer_cases() {
    let (device, queue) = crate::gpu_tests::gpu();
    for (index, case) in reference()["layers"].as_array().unwrap().iter().enumerate() {
        let layers: Vec<Layer> = case["layers"]
            .as_array()
            .unwrap()
            .iter()
            .map(layer_from_json)
            .collect();
        let got = run_layers(
            &device,
            &queue,
            &words(&case["source"]),
            extent(&case["extent"]),
            &layers,
            case["flip"].as_bool().unwrap(),
        )
        .unwrap();
        let expected: Vec<u8> = case["expected"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|pixel| pixel.as_array().unwrap().iter().map(byte))
            .collect();
        assert_eq!(got, expected, "layer case {index}");
    }
}

#[test]
#[ignore = "timing diagnostic; run separately"]
fn integer_2d_pass_timing() {
    use std::time::Instant;
    let (device, queue) = crate::gpu_tests::gpu();
    let cases = [
        ("1024 one-pixel sprites", [1u32, 1], 1024u32),
        ("16 256x256 sprites", [256, 256], 16),
        ("16 320x240 layers", [320, 240], 16),
    ];
    let extent = [1280u32, 960];
    for (name, side, count) in cases {
        let is_layers = name.ends_with("layers");
        let words_per = side[0] * side[1];
        let pixels = storage(&device, &vec![0xFF12_3456; (words_per * count) as usize]);
        let destination = storage(&device, &vec![0; extent[0] as usize * extent[1] as usize]);
        let texture = output_texture(&device, extent);
        let sprites: Vec<Sprite> = (0..count)
            .map(|i| {
                Sprite::opaque(
                    i * words_per,
                    side[0],
                    side,
                    [
                        (i * 37 % (extent[0] - side[0])).cast_signed(),
                        (i * 53 % (extent[1] - side[1])).cast_signed(),
                    ],
                    [0, 0, extent[0].cast_signed(), extent[1].cast_signed()],
                )
            })
            .collect();
        let layers: Vec<Layer> = (0..count)
            .map(|i| Layer::Image {
                first: i * words_per,
                size: side,
                clip: [0, 0, extent[0].cast_signed(), extent[1].cast_signed()],
                low_byte_is_alpha: false,
                opacity: 255,
            })
            .collect();
        let sprite_pass = SpriteStampPass::new(&device);
        let layer_pass = LayerCompositePass::new(&device);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        if is_layers {
            layer_pass
                .compose(&device, &mut encoder, &pixels, &texture, &layers, false)
                .unwrap();
        } else {
            sprite_pass
                .stamp(
                    &device,
                    &mut encoder,
                    &pixels,
                    &destination,
                    extent,
                    &sprites,
                )
                .unwrap();
        }
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let mut record_total = std::time::Duration::ZERO;
        let mut idle_total = std::time::Duration::ZERO;
        for _ in 0..5 {
            let start = Instant::now();
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            if is_layers {
                layer_pass
                    .compose(&device, &mut encoder, &pixels, &texture, &layers, false)
                    .unwrap();
            } else {
                sprite_pass
                    .stamp(
                        &device,
                        &mut encoder,
                        &pixels,
                        &destination,
                        extent,
                        &sprites,
                    )
                    .unwrap();
            }
            record_total += start.elapsed();
            let start = Instant::now();
            queue.submit([encoder.finish()]);
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            idle_total += start.elapsed();
        }
        println!(
            "{name}: CPU record {:?}/call; submit-to-idle {:?}/call",
            record_total / 5,
            idle_total / 5
        );
    }
}
