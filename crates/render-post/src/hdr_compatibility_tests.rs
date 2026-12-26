use super::*;

#[test]
fn gpu_tent_bloom_preserves_previous_mixed_sign_extraction() {
    let (device, queue) = crate::gpu_tests::gpu();
    let settings = HdrPostSettings {
        bloom: Some(Bloom {
            policies: crate::BloomPolicies::default(),
            threshold: 1.0,
            knee: 0.0,
            intensity: 1.0,
            levels: 3,
        }),
        ..HdrPostSettings::default()
    };
    let chain = chain(&device, &settings, [9, 7]);
    step(
        &device,
        &queue,
        &chain,
        0,
        "return vec4<f32>(4.0,-2.0,1.0,1.0);",
        false,
    );
    let bloom = chain.configured[0].resources.textures.last().unwrap();
    // The tent stages preserve a constant field; extraction used positive channels only.
    let expected = [4.0, 0.0, 1.0].map(|v| v * (4.0 - 1.0) / 4.0);
    for pixel in pixels(&device, &queue, bloom).chunks_exact(8) {
        for (channel, want) in pixel.chunks_exact(2).zip(expected) {
            let got = crate::tone_map_gpu_tests::half(channel);
            assert!((got - want).abs() < 0.002, "{got} != {want}");
        }
    }
}

#[test]
fn gpu_graded_aces_preserves_previous_positive_input() {
    let (device, queue) = crate::gpu_tests::gpu();
    let grading = crate::ColorGrading {
        linear_scale: 0.75,
        ..Default::default()
    };
    let factory = ToneMapOutput::new(
        wgpu::TextureFormat::Rgba8UnormSrgb,
        1.0,
        ToneMap::AcesFitted,
    )
    .unwrap()
    .with_effects(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        HdrPostSettings {
            grading,
            ..HdrPostSettings::default()
        },
    )
    .unwrap();
    let chain = PostChain::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([3, 3], wgpu::TextureFormat::Rgba16Float, 1),
        Resources::default(),
        factory,
        crate::SceneDepth::Independent,
    )
    .unwrap();
    let out = step(
        &device,
        &queue,
        &chain,
        0,
        "return vec4<f32>(-0.75,0.5,0.25,1.0);",
        false,
    );
    let expected = grading.evaluate(
        ToneMap::AcesFitted,
        [0.0, 0.5, 0.25],
        1.0,
        [0.0; 3],
        0.0,
        [0.5; 2],
    );
    for pixel in pixels(&device, &queue, &out).chunks_exact(4) {
        for (&actual, expected) in pixel.iter().zip(expected) {
            let code = crate::fxaa_tolerance_tests::encoded_steps(expected, true);
            crate::fxaa_tolerance_tests::assert_code_within(
                actual,
                code,
                0.0,
                "graded positive HDR",
            );
        }
        assert_eq!(pixel[3], 255);
    }
}
