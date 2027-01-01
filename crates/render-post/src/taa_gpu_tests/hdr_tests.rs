use super::*;

#[test]
fn native_history_caps_only_positive_scene_overflow_before_filtering() {
    use crate::taa_hdr_test_input::{capped, scene};
    let history = noisy([13, 7], 3);
    let mut case = Case::new(capped([13, 7]), history);
    case.jitter = [0.3125, -0.4375];
    let expected = assert_matches_reference(&case, "main native formula on capped scene");
    case.color = scene([13, 7]);
    let (actual, history) = run(&case);
    assert_eq!(actual, expected);
    assert_eq!(history, expected);
}

fn assert_saturated_history_reprojects(case: &mut Case, at: usize, max: f32, shader_red: f32) {
    let (output, history, depth) = run_with_depth(case);
    let size = case.color.size;
    assert!(history.iter().flatten().all(|v| (0.0..=max).contains(v)));
    assert_eq!(
        history[at].map(f32::to_bits),
        [max, max, max, 0.625].map(f32::to_bits)
    );
    assert_eq!(
        output[at].map(f64::to_bits),
        history[at].map(|v| f64::from(v).to_bits())
    );
    assert_eq!(depth[at].to_bits(), 2.0_f32.to_bits());

    let stored = history[at];
    case.color = Image::from_fn(size, |x, _| {
        let value = match x {
            2 => 32_768.0,
            3 => max,
            _ => 0.0,
        };
        [value, value, value, 0.625]
    });
    case.history = Image {
        size,
        pixels: history,
    };
    case.depth_history = Some(Depth {
        size,
        values: depth,
        planes: vec![],
    });
    case.reprojection = IDENTITY;
    case.settings.history_weight = 0.5;
    let (reprojected, _) = run(case);
    case.valid = false;
    let (reset, _) = run(case);
    assert_eq!(
        reset[at].map(f64::to_bits),
        [32_768.0, 32_768.0, 32_768.0, 0.625].map(f64::to_bits)
    );
    assert!(
        (40_960.0..f64::from(max)).contains(&reprojected[at][0]),
        "reprojection did not reuse finite history: {:?}",
        reprojected[at],
    );
    println!(
        "shader store input: {shader_red}; half history: {stored:?}; next frame red: {} vs reset {}",
        reprojected[at][0], reset[at][0]
    );
}

#[test]
fn native_catmull_rom_overshoot_saturates_history_and_is_reprojected() {
    const MAX: f32 = 65_504.0;
    const SIZE: [i32; 2] = [8, 4];
    const AT: usize = 10; // (2, 1)
    let current = |middle| {
        Image::from_fn(SIZE, |x, _| {
            let value = match x {
                2 => middle,
                3 => MAX,
                _ => 0.0,
            };
            [value, value, value, 0.625]
        })
    };
    let stripe = Image::from_fn(SIZE, |x, _| gray(if x == 1 || x == 2 { MAX } else { 0.0 }));
    let mut case = Case::new(current(64_000.0), stripe);
    // Halfway between the saturated texels, Catmull-Rom weights add 12.5% to the peak.
    case.reprojection = translation([-1.0 / f64::from(SIZE[0]), 0.0]);
    case.depth_terms = [-0.5, 2.0];
    case.depth_history = Some(Depth::from_fn(SIZE, |_, _| 2.0));
    assert!(case.expected()[AT][0] < f64::from(MAX));
    case.settings.clip_scale = 2.0;
    case.settings.validate().unwrap();
    let unclamped = case.expected()[AT][0];
    assert!(
        unclamped > f64::from(MAX) + 512.0,
        "unclamped reference: {unclamped}"
    );

    // Some backends saturate half-float writes. Change just the resolve's output format to
    // observe the shader's store input independently of the backend's half conversion.
    let shader_red = probe_red(&case, AT);
    assert_eq!(
        shader_red.to_bits(),
        MAX.to_bits(),
        "shader store input: {shader_red}; unclamped reference: {unclamped}"
    );
    assert_saturated_history_reprojects(&mut case, AT, MAX, shader_red);
}

fn probe_red(case: &Case, pixel: usize) -> f32 {
    let (device, queue) = crate::gpu_tests::gpu();
    let size = case.size();
    let format = wgpu::TextureFormat::Rgba32Float;
    let targets = taa_gpu::Targets {
        output: worldrunner_render_gpu::census::MemoryCensus::new()
            .create_texture(
                &device,
                "native TAA store probe",
                worldrunner_render_gpu::census::ResourceClass::RenderTarget,
                &wgpu::TextureDescriptor {
                    label: Some("native TAA store probe"),
                    size: wgpu::Extent3d {
                        width: size[0],
                        height: size[1],
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC
                        | wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                },
            )
            .unwrap(),
        ..taa_gpu::allocate(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            size,
        )
        .unwrap()
    };
    encode_case(case, (&device, &queue), &targets);
    let bytes = Readback::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new(size, format, 1),
        1024,
    )
    .unwrap()
    .read(&device, &crate::test_authority(&queue), &targets.output)
    .unwrap();
    f32::from_le_bytes(bytes[pixel * 16..pixel * 16 + 4].try_into().unwrap())
}
