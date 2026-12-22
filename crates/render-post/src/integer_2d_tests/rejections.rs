//! Inputs the integer 2D passes refuse, and the limits they accept.
use super::*;

#[test]
fn stamp_rejects_bad_destination_extents() {
    let (device, queue) = crate::gpu_tests::gpu();
    let good = Sprite::opaque(0, 1, [1, 1], [0, 0], FULL_CLIP);
    assert_eq!(
        run_stamp(&device, &queue, &[1], &[0], [0, 1], &[good]),
        Err(Integer2dError::EmptyExtent { extent: [0, 1] })
    );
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

#[test]
fn stamp_rejects_bad_sprites() {
    let (device, queue) = crate::gpu_tests::gpu();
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
fn stamp_rejects_bad_palettes() {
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
}

#[test]
fn stamp_rejects_oversized_work() {
    let (device, queue) = crate::gpu_tests::gpu();
    let good = Sprite::opaque(0, 1, [1, 1], [0, 0], FULL_CLIP);
    assert_eq!(
        run_stamp(&device, &queue, &[1], &[0], [1, 1], &vec![good; 1_025]),
        Err(Integer2dError::TooManySprites { limit: 1_024 })
    );
    // 1,024 sprites of 128x128 visible pixels are exactly the work limit.
    let at_limit = Sprite::opaque(0, 128, [128, 128], [0, 0], FULL_CLIP);
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &vec![7; 128 * 128],
            &[0],
            [128, 128],
            &vec![at_limit; 1_024],
        ),
        Ok(vec![7; 128 * 128])
    );
    let over_limit = Sprite::opaque(0, 129, [129, 128], [0, 0], FULL_CLIP);
    assert_eq!(
        run_stamp(
            &device,
            &queue,
            &vec![7; 129 * 128],
            &[0],
            [129, 128],
            &vec![over_limit; 1_024],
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
        divisor: BlendDivisor::By255,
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
                opacity: 255,
                divisor: BlendDivisor::By255,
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
                opacity: 255,
                divisor: BlendDivisor::By255,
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
                opacity: 255,
                divisor: BlendDivisor::By255,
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
                    opacity: 0,
                    divisor: BlendDivisor::By255,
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
        divisor: BlendDivisor::By255,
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
fn layer_rejects_bad_pixel_buffers() {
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
}

#[test]
fn layer_rejects_bad_destination_textures() {
    let (device, _queue) = crate::gpu_tests::gpu();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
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
