use super::*;

fn effective_mask_probe(context: &GpuContext) -> ScenePipelines {
    // Classify the actual sampled argument before radiance or HDR output arithmetic.
    // Integer bit tests keep the diagnostic independent of backend NaN comparisons.
    let probe = r"
fn emission_mask_probe(mask: f32) -> vec3<f32> {
    let magnitude = bitcast<u32>(mask) & 0x7fffffffu;
    if magnitude >= 0x7f800000u {
        return vec3<f32>(0.0, 1.0, select(0.0, 1.0, magnitude > 0x7f800000u));
    }
    return vec3<f32>(mask, 0.0, 0.0);
}
";
    emission_probe_pipelines(context, "emission_mask_probe(emission)", probe)
}

#[test]
fn explicit_black_half_float_mask_upload_backend_smoke() {
    // Filtering can sanitize nonfinite texels. Probe for diagnostics, and leave
    // the guarantee for nonfinite helper inputs to the post-sampler test.
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let probe = effective_mask_probe(&context);
    let stock = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let black = emission_material(Some(TextureHandle::from_raw(1)))
        .with_emission_color(SceneEmissionColor::new([0; 3]).unwrap());
    let read = |red, pipelines| {
        let source = emission_scene(
            false,
            vec![
                texels(1, Box::new([16, 12, 20, 255])),
                half_float_emission_mask(red),
            ],
            &black,
            false,
        );
        let frame = face_on_frame(&source, false);
        center_hdr_rgb(
            &context,
            &draw_forward(&context, &source, &frame, pipelines),
        )
    };
    let finite = read(half::f16::from_f32(0.5), &probe);
    assert_rgb(16 * 32 + 16, finite, [0.5, 0.0, 0.0]);
    let cases = [half::f16::INFINITY, half::f16::NAN];
    for input in cases {
        let [finite, nonfinite, nan] = read(input, &probe);
        eprintln!(
            "half-float mask 0x{:04x} effective sample: finite value={finite:?}, nonfinite={nonfinite}, NaN={nan}",
            input.to_bits(),
        );
    }
    for input in cases {
        let rgb = read(input, &stock);
        assert!(
            rgb.into_iter().all(|lane| lane.abs().to_bits() == 0),
            "explicit black with half-float mask 0x{:04x}: expected zero HDR RGB, got {rgb:?}",
            input.to_bits(),
        );
    }
}
