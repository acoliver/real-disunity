use super::*;

#[test]
fn invalid_frame_targets_fail_without_gpu_validation_errors() {
    let (device, _) = crate::gpu_tests::gpu();
    for (format, samples, expected) in [
        (
            wgpu::TextureFormat::Depth32Float,
            1,
            PostError::NonColorFormat(wgpu::TextureFormat::Depth32Float),
        ),
        (
            wgpu::TextureFormat::Rgba8Uint,
            4,
            PostError::UnsupportedResolve(wgpu::TextureFormat::Rgba8Uint),
        ),
        (
            wgpu::TextureFormat::R32Float,
            4,
            PostError::UnsupportedResolve(wgpu::TextureFormat::R32Float),
        ),
    ] {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let result = FrameTargets::new(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new([8, 8], format, samples),
            crate::TargetOptions::default(),
            crate::SceneDepth::Independent,
        );
        let validation = pollster::block_on(scope.pop());
        assert_eq!(result.err(), Some(expected));
        assert!(
            validation.is_none(),
            "unexpected GPU validation: {validation:?}"
        );
    }
}

#[test]
fn copy_texture_load_preserves_float32_without_requiring_filterability() {
    for optional in [wgpu::Features::empty(), wgpu::Features::FLOAT32_FILTERABLE] {
        let (device, queue) = crate::gpu_tests::gpu_with_optional_features(optional);
        for format in [
            wgpu::TextureFormat::R32Float,
            wgpu::TextureFormat::Rgba32Float,
        ] {
            assert_eq!(
                format.sample_type(None, Some(device.features())),
                Some(wgpu::TextureSampleType::Float {
                    filterable: device
                        .features()
                        .contains(wgpu::Features::FLOAT32_FILTERABLE),
                }),
            );
            let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let config = FrameConfig::new([3, 2], format, 1);
            let chain = PostChain::new(
                &device,
                &worldrunner_render_gpu::census::MemoryCensus::new(),
                config,
                Resources::default(),
                CopyOutput::new(&device, format),
                crate::SceneDepth::Independent,
            )
            .unwrap();
            let output = color_texture(&device, "float32 copy", config.size, format);
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            clear_hdr(&mut encoder, chain.targets());
            chain.encode(
                &mut encoder,
                &output.create_view(&wgpu::TextureViewDescriptor::default()),
            );
            queue.submit([encoder.finish()]);
            let mut readback = Readback::new(
                &device,
                &worldrunner_render_gpu::census::MemoryCensus::new(),
                config,
                1024,
            )
            .unwrap();
            let original = readback
                .read(
                    &device,
                    &crate::test_authority(&queue),
                    chain.targets().texture(),
                )
                .unwrap();
            let copied = readback
                .read(&device, &crate::test_authority(&queue), &output)
                .unwrap();
            let validation = pollster::block_on(scope.pop());
            assert_eq!(&original[..4], &2.5_f32.to_le_bytes());
            assert_eq!(
                copied, original,
                "float32 source/output stay unclamped and exact"
            );
            assert!(
                validation.is_none(),
                "unexpected GPU validation: {validation:?}"
            );
        }
    }
}

#[test]
fn hdr_four_sample_resolve_and_copy_preserve_values_outside_unorm_range() {
    let (device, queue) = crate::gpu_tests::gpu();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let format = wgpu::TextureFormat::Rgba16Float;
    let factory = CopyOutput::new(&device, format);
    let mut chain = PostChain::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([17, 9], format, 4),
        Resources::default(),
        factory.clone(),
        crate::SceneDepth::Independent,
    )
    .unwrap();
    for size in [[17, 9], [5, 3]] {
        chain.resize(&device, size).unwrap();
        chain.reconfigure(&device, factory.clone()).unwrap();
        let output = color_texture(&device, "HDR resolve copy", size, format);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        clear_hdr(&mut encoder, chain.targets());
        chain.encode(
            &mut encoder,
            &output.create_view(&wgpu::TextureViewDescriptor::default()),
        );
        queue.submit([encoder.finish()]);
        let mut readback = Readback::new(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new(size, format, 1),
            4096,
        )
        .unwrap();
        let pixels = readback
            .read(&device, &crate::test_authority(&queue), &output)
            .unwrap();
        assert_eq!(
            pixels.len(),
            usize::try_from(size[0] * size[1] * 8).unwrap()
        );
        for pixel in pixels.chunks_exact(8) {
            assert_eq!(pixel, [0x00, 0x41, 0x00, 0xb8, 0x00, 0x34, 0x00, 0x38]);
        }
    }
    let validation = pollster::block_on(scope.pop());
    assert!(
        validation.is_none(),
        "unexpected GPU validation: {validation:?}"
    );
}

#[test]
fn copy_rejects_integer_sources_without_gpu_validation_errors() {
    let (device, _) = crate::gpu_tests::gpu();
    for format in [
        wgpu::TextureFormat::Rgba8Uint,
        wgpu::TextureFormat::Rgba8Sint,
    ] {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let targets = FrameTargets::new(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new([8, 8], format, 1),
            crate::TargetOptions::default(),
            crate::SceneDepth::Independent,
        )
        .unwrap();
        assert!(targets.resolve().is_none());
        let result = CopyOutput::new(&device, wgpu::TextureFormat::Rgba8Unorm).build(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            &targets,
            &Resources::default(),
        );
        let validation = pollster::block_on(scope.pop());
        assert_eq!(result.err(), Some(PostError::CopySourceFormat(format)));
        assert!(
            validation.is_none(),
            "unexpected GPU validation: {validation:?}"
        );
    }
}

#[test]
fn copy_rejects_non_float_or_non_renderable_outputs_without_gpu_validation_errors() {
    let (device, _) = crate::gpu_tests::gpu();
    for format in [
        wgpu::TextureFormat::Rgba8Uint,
        wgpu::TextureFormat::Rgba8Sint,
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureFormat::Stencil8,
        wgpu::TextureFormat::Rgba8Snorm,
        wgpu::TextureFormat::Rg11b10Ufloat,
        wgpu::TextureFormat::Bc1RgbaUnorm,
    ] {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let result = PostChain::new(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba8Unorm, 1),
            Resources::default(),
            CopyOutput::new(&device, format),
            crate::SceneDepth::Independent,
        );
        let validation = pollster::block_on(scope.pop());
        assert_eq!(result.err(), Some(PostError::CopyOutputFormat(format)));
        assert!(
            validation.is_none(),
            "unexpected GPU validation: {validation:?}"
        );
    }
}

#[test]
fn copy_preserves_pattern_orientation_alpha_and_every_srgb_code() {
    let (device, queue) = crate::gpu_tests::gpu();
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ] {
        let config = FrameConfig::new([257, 3], format, 1);
        let chain = PostChain::new(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            config,
            Resources::default(),
            CopyOutput::new(&device, format),
            crate::SceneDepth::Independent,
        )
        .unwrap();
        let pipeline = pattern_pipeline(&device, format);
        let output = color_texture(&device, "exact copy probe", config.size, format);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        fullscreen_pass(
            &mut encoder,
            Some("pattern"),
            wgpu::RenderPassColorAttachment {
                view: chain.targets().scene(),
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            },
            &pipeline,
            &[],
        );
        chain.encode(
            &mut encoder,
            &output.create_view(&wgpu::TextureViewDescriptor::default()),
        );
        queue.submit([encoder.finish()]);
        let mut readback = Readback::new(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            config,
            1024 * 1024,
        )
        .unwrap();
        let original = readback
            .read(
                &device,
                &crate::test_authority(&queue),
                chain.targets().texture(),
            )
            .unwrap();
        let copied = readback
            .read(&device, &crate::test_authority(&queue), &output)
            .unwrap();
        assert_ne!(&original[..4], &original[4..8]);
        assert_ne!(&original[..4], &original[257 * 4..258 * 4]);
        let red: std::collections::BTreeSet<_> =
            original.chunks_exact(4).map(|pixel| pixel[0]).collect();
        assert_eq!(red.len(), 256, "pattern exercises every encoded value");
        assert_codes_within_intended(format, &original, &copied);
    }
}

fn assert_codes_within_intended(format: wgpu::TextureFormat, original: &[u8], copied: &[u8]) {
    // The pattern is a plain integer code per channel, so the CPU holds the exact intended
    // code of every texel. `original` comes from `pow`, a division and the attachment's
    // encoding; `copied` additionally passes the sampler's decode and a second encoding, so
    // neither is a byte transfer: the values `n / 255` (or their linear form) are not
    // representable in f32. Each is compared with the intended code within `OUTPUT_STEPS`
    // (nearest rounding 0.5, transfer precision 0.1, arithmetic 0.025). Extra terms: the
    // copy adds one more implementation-precision transfer (0.1, sRGB only), and `pow` is
    // `exp2(2.4 log2 x)` with `log2` at most `2^-21` absolute: a relative error of
    // `2.4 ln2 2^-21 + 24 * 2^-23 = 3.7e-6` in the linear value, times the steepest
    // `l ds/dl = 112` steps, is 0.0004, taken as 0.001 for the sRGB pattern. Both bounds stay
    // below one code, so on integer codes a conforming driver reproduces the intended
    // code; the assertion states the bound so a driver outside it is reported.
    let srgb = format.is_srgb();
    let pattern_error = if srgb { 0.001 } else { 0.0 };
    let copy_error = pattern_error + if srgb { 0.1 } else { 0.0 };
    for (index, (original, copied)) in original
        .chunks_exact(4)
        .zip(copied.chunks_exact(4))
        .enumerate()
    {
        let (x, y) = (index % 257, index / 257);
        let intended = [x % 256, y * 71, (x * 17) % 256, (x * 23) % 256];
        for channel in 0..4 {
            let reference = f64::from(u16::try_from(intended[channel]).unwrap());
            let context = format!("{format:?} ({x}, {y}) channel {channel}");
            crate::fxaa_tolerance_tests::assert_code_within(
                original[channel],
                reference,
                pattern_error,
                &context,
            );
            crate::fxaa_tolerance_tests::assert_code_within(
                copied[channel],
                reference,
                copy_error,
                &context,
            );
        }
    }
}

fn pattern_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("encoded color pattern"), source: wgpu::ShaderSource::Wgsl(r"
override SRGB: bool = false;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}
fn linear(code: f32) -> f32 {
    let v = code / 255.0;
    return select(pow((v + 0.055) / 1.055, 2.4), v / 12.92, v <= 0.04045);
}
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let x = u32(p.x); let y = u32(p.y);
    let codes = vec3<f32>(f32(x % 256u), f32(y * 71u), f32((x * 17u) % 256u));
    return vec4<f32>(select(codes / 255.0, vec3<f32>(linear(codes.r), linear(codes.g), linear(codes.b)), SRGB), f32((x * 23u) % 256u) / 255.0);
}
".into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    fullscreen_pipeline(
        device,
        FullscreenDescriptor {
            label: None,
            layout: &layout,
            module: &module,
            vertex_entry: "vs",
            fragment_entry: "fs",
            format,
            constants: &[("SRGB", if format.is_srgb() { 1.0 } else { 0.0 })],
        },
    )
}

fn clear_hdr(encoder: &mut wgpu::CommandEncoder, targets: &FrameTargets) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("HDR copy source"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: targets.scene(),
            depth_slice: None,
            resolve_target: targets.resolve(),
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color {
                    r: 2.5,
                    g: -0.5,
                    b: 0.25,
                    a: 0.5,
                }),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..wgpu::RenderPassDescriptor::default()
    });
}

/// A game's finished screen shown the way play's window shows it: the screen is sampled into
/// the `Rgba16Float` scene colour, which the `ToneMap::Clamp` output writes to an sRGB target.
/// Every 8-bit code reaches the output unchanged.
#[test]
fn a_screen_through_the_clamp_output_keeps_every_srgb_code() {
    let (device, queue) = crate::gpu_tests::gpu();
    let size = [257, 3];
    let screen_format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let screen = color_texture(&device, "game screen", size, screen_format);
    let config = FrameConfig::new(size, wgpu::TextureFormat::Rgba16Float, 1);
    let chain = PostChain::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        config,
        Resources::default(),
        crate::ToneMapOutput::new(screen_format, 1.0, crate::ToneMap::Clamp).unwrap(),
        crate::SceneDepth::Independent,
    )
    .unwrap();
    let copy = CopyOutput::bottom_first(&device, config.format)
        .source(
            &device,
            &crate::AttachmentView::new(crate::ResourceRef::new("game screen"), &screen).unwrap(),
        )
        .unwrap();
    let output = color_texture(&device, "window", size, screen_format);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    fullscreen_pass(
        &mut encoder,
        Some("screen pattern"),
        wgpu::RenderPassColorAttachment {
            view: &screen.create_view(&wgpu::TextureViewDescriptor::default()),
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        },
        &pattern_pipeline(&device, screen_format),
        &[],
    );
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("screen into scene colour"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: chain.targets().scene(),
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        copy.record(&mut pass);
    }
    chain.encode(
        &mut encoder,
        &output.create_view(&wgpu::TextureViewDescriptor::default()),
    );
    queue.submit([encoder.finish()]);
    assert_screen_output_codes(&device, &queue, &output, &screen, size, screen_format);
}

fn assert_screen_output_codes(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    output: &wgpu::Texture,
    screen: &wgpu::Texture,
    size: [u32; 2],
    screen_format: wgpu::TextureFormat,
) {
    let readable = FrameConfig::new(size, screen_format, 1);
    let mut readback = Readback::new(
        device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        readable,
        1024 * 1024,
    )
    .unwrap();
    let shown = readback
        .read(device, &crate::test_authority(queue), output)
        .unwrap();
    let drawn = readback
        .read(device, &crate::test_authority(queue), screen)
        .unwrap();
    assert_screen_pattern_rows(&drawn, &shown);
}

fn assert_screen_pattern_rows(drawn: &[u8], shown: &[u8]) {
    let row = 257 * 4;
    for y in 0..3 {
        // The screen's first stored row is its bottom row.
        let source = &drawn[(2 - y) * row..(3 - y) * row];
        let window = &shown[y * row..(y + 1) * row];
        assert_eq!(window, source, "row {y}");
    }
    let red: std::collections::BTreeSet<_> = drawn.chunks_exact(4).map(|pixel| pixel[0]).collect();
    assert_eq!(red.len(), 256, "the pattern exercises every code");
}

/// Four bytes for each pixel of `size`; the first two channels hold all 256 codes.
fn every_eight_bit_code(size: [u32; 2]) -> Vec<u8> {
    (0..size[1])
        .flat_map(|y| (0..size[0]).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let code = |value: u32| u8::try_from(value % 256).unwrap();
            [
                code(x),
                code(255 - x),
                code(x * 7 + y * 13),
                code(x * 31 + y),
            ]
        })
        .collect()
}

fn assert_uploaded_rows(uploaded: &[u8], scene: &[u8], copied: &[u8], format: wgpu::TextureFormat) {
    let row = 256 * 4;
    let rows = uploaded.len() / row;
    for y in 0..rows {
        // The seed's first stored row is the displayed bottom row.
        let expected = &uploaded[(rows - 1 - y) * row..(rows - y) * row];
        assert_eq!(
            &scene[y * row..(y + 1) * row],
            expected,
            "{format:?} scene row {y}"
        );
        assert_eq!(
            &copied[y * row..(y + 1) * row],
            expected,
            "{format:?} copy row {y}"
        );
    }
}

fn copy_chain(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    config: FrameConfig,
) -> PostChain<CopyOutput> {
    PostChain::new(
        device,
        census,
        config,
        Resources::default(),
        CopyOutput::new(device, config.format),
        crate::SceneDepth::Independent,
    )
    .unwrap()
}

/// Eight-bit bytes uploaded to a screen reach the standard copy's output unchanged, for the
/// linear and the sRGB attachment alike. Each of the first two channels holds all 256 codes,
/// so no code can be remapped, rounded to a neighbour or clamped without the test seeing it.
#[test]
fn standard_copy_round_trips_every_eight_bit_code_exactly() {
    let (device, queue) = crate::gpu_tests::gpu();
    let size = [256, 4];
    let uploaded = every_eight_bit_code(size);
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    ] {
        let screen = crate::taa_gpu_test_support::sampled(&device, "uploaded bytes", size, format);
        crate::taa_gpu_test_support::write_texture(&queue, &screen, &uploaded, 4);
        let config = FrameConfig::new(size, format, 1);
        let census = worldrunner_render_gpu::census::MemoryCensus::new();
        let chain = copy_chain(&device, &census, config);
        let seed = CopyOutput::bottom_first(&device, format)
            .source(
                &device,
                &crate::AttachmentView::new(crate::ResourceRef::new("uploaded bytes"), &screen)
                    .unwrap(),
            )
            .unwrap();
        let output = color_texture(&device, "standard copy", size, format);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("uploaded bytes into scene colour"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: chain.targets().scene(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            seed.record(&mut pass);
        }
        chain.encode(
            &mut encoder,
            &output.create_view(&wgpu::TextureViewDescriptor::default()),
        );
        queue.submit([encoder.finish()]);
        let mut readback = Readback::new(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            config,
            1024 * 1024,
        )
        .unwrap();
        let scene = readback
            .read(
                &device,
                &crate::test_authority(&queue),
                chain.targets().texture(),
            )
            .unwrap();
        let copied = readback
            .read(&device, &crate::test_authority(&queue), &output)
            .unwrap();
        assert_uploaded_rows(&uploaded, &scene, &copied, format);
    }
}
