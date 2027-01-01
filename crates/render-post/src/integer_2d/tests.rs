//! GPU tests for the integer 2D passes. All expectations are hand computed
//! from the spec; the reference file is read through `serde_json` and run
//! case by case.
use crate::{
    BlendDivisor, Integer2dError, Layer, LayerCompositePass, Sprite, SpriteMode, SpriteStampPass,
};
use wgpu::util::DeviceExt;

mod reference;
mod rejections;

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
        &worldrunner_render_gpu::census::MemoryCensus::new(),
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
        include_str!("../sprite_stamp.wgsl"),
        include_str!("../layer_composite.wgsl"),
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
fn opaque_image_preserves_every_colour_channel_value() {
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
            low_byte_is_alpha: false,
            opacity: 255,
            divisor: BlendDivisor::By255,
        }],
        false,
    )
    .unwrap();
    for (value, pixel) in got.chunks_exact(4).enumerate() {
        let channel = u8::try_from(value).unwrap();
        assert_eq!(
            pixel,
            [channel, channel, channel, 255],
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
                divisor: BlendDivisor::By255,
            }],
            false,
        )
        .unwrap();
    queue.submit([encoder.finish()]);
    let mut readback = crate::Readback::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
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
                opacity: 128,
                divisor: BlendDivisor::By255,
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
                divisor: BlendDivisor::By255,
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
                divisor: BlendDivisor::By255,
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
                divisor: BlendDivisor::By255,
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
                divisor: BlendDivisor::By255,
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
        divisor: BlendDivisor::By255,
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
                opacity: 255,
                divisor: BlendDivisor::By255,
            }],
            false
        )
        .unwrap(),
        [20, 30, 40, 255]
    );
}

const fn cyan(opacity: u8, divisor: BlendDivisor) -> Layer {
    Layer::Colour {
        rgb: [0, 255, 255],
        opacity,
        divisor,
    }
}

const fn red(opacity: u8, divisor: BlendDivisor) -> Layer {
    Layer::Colour {
        rgb: [255, 0, 0],
        opacity,
        divisor,
    }
}

#[test]
fn blend_divisor_changes_partial_weights_only() {
    let (device, queue) = crate::gpu_tests::gpu();
    // At weight 128, green is 255 * 128 / 255 = 128 or 255 * 128 / 256 = 127.
    for (divisor, half) in [
        (BlendDivisor::By255, [127, 128, 128, 255]),
        (BlendDivisor::By256, [127, 127, 127, 255]),
    ] {
        for (opacity, expected) in [
            (0, [255, 0, 0, 255]),
            (128, half),
            (255, [0, 255, 255, 255]),
        ] {
            let layers = [red(255, BlendDivisor::By255), cyan(opacity, divisor)];
            assert_eq!(
                run_layers(&device, &queue, &[], [1, 1], &layers, false).unwrap(),
                expected,
                "{divisor:?} at opacity {opacity}"
            );
        }
    }
}

#[test]
fn each_layer_blends_with_its_own_divisor() {
    let (device, queue) = crate::gpu_tests::gpu();
    // Green is 255 * 128 / 255 = 128 after cyan, then 128 * 128 / 256 = 64.
    // Using either divisor for both layers gives 63.
    let layers = [
        red(255, BlendDivisor::By255),
        cyan(128, BlendDivisor::By255),
        red(128, BlendDivisor::By256),
    ];
    assert_eq!(
        run_layers(&device, &queue, &[], [1, 1], &layers, false).unwrap(),
        [191, 64, 64, 255]
    );
}
