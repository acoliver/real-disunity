use super::*;

#[test]
fn gpu_and_cpu_agree_on_capped_hdr_for_all_tone_curves() {
    let (device, queue) = crate::gpu_tests::gpu();
    let neutral = crate::ColorGrading::default();
    let settings = HdrPostSettings {
        grading: neutral,
        ..HdrPostSettings::default()
    };
    for curve in [
        ToneMap::Reinhard,
        ToneMap::Filmic,
        ToneMap::AcesFitted,
        ToneMap::Clamp,
    ] {
        for exposure in [1.0, 0.5 / 65_504.0, 0.0] {
            let chain = OverflowReadback::with_curve(&device, &settings, [4, 1], exposure, curve);
            let out = OverflowReadback::step(
                &chain,
                &device,
                &queue,
                "let values = array<f32, 4>(80000.0, bitcast<f32>(0x7f800000u), 65504.0, bitcast<f32>(0x7fc00000u));
                 let v = values[u32(p.x)]; return vec4<f32>(v,v,v,1.0);",
            );
            let bytes = pixels(&device, &queue, &out);
            assert_eq!(&bytes[..4], &bytes[4..8], "{curve:?}, exposure={exposure}");
            assert_eq!(&bytes[..4], &bytes[8..12], "{curve:?}, exposure={exposure}");
            for (pixel, radiance) in
                bytes
                    .chunks_exact(4)
                    .zip([80_000.0, f64::INFINITY, 65_504.0, f64::NAN])
            {
                let expected =
                    neutral.evaluate(curve, [radiance; 3], exposure, [0.0; 3], 0.0, [0.5; 2]);
                for (&actual, linear) in pixel[..3].iter().zip(expected) {
                    let encoded = crate::tone_map_gpu_tests::encode(linear) * 255.0;
                    assert!(
                        (f64::from(actual) - encoded).abs() <= 1.0,
                        "{curve:?}, exposure={exposure}, radiance={radiance}: CPU={encoded}, GPU={pixel:?}",
                    );
                }
                assert_eq!(pixel[3], 255);
            }
        }
    }
}
