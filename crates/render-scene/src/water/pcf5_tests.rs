use super::*;
use worldrunner_render_plan::{SceneWaterShadowFilter, SceneWaterShadowResponse};

#[test]
fn pcf5_is_opt_in_and_per_body_without_changing_default_source() {
    let mut body = settings();
    let source = water_source(true);
    let baseline = terms::uniforms(&body, 0).map(f32::to_bits);
    assert_eq!(shadow_response::specialize(&source, 0, true), source);
    assert_eq!(
        shadow_response::specialize(&source, shadow_response::SPECIALIZATION, true),
        source
    );
    body.material.shadow_response = Some(SceneWaterShadowResponse::default());
    assert_eq!(terms::uniforms(&body, 0).map(f32::to_bits), baseline);
    assert_eq!(terms::mask(&[body.clone()]), 0);
    body.material.shadow_response.as_mut().unwrap().filter = SceneWaterShadowFilter::WeightedPcf5;
    let key = terms::mask(&[body.clone()]);
    let filtered = shadow_response::specialize(&source, key, true);
    assert!(filtered.contains("rd_shadow_array_weighted_pcf5"));
    assert!(
        filtered.contains(
            "water_filtered_raw_sunlight_visibility(position, water_shadow_normal(normal))"
        )
    );
    assert!(filtered.contains("let ambient_visibility = raw_sunlight_visibility"));
    assert_eq!(terms::uniforms(&body, 0)[31].to_bits(), 4.0f32.to_bits());
    assert_eq!(terms::uniforms(&settings(), 0).map(f32::to_bits), baseline);
    let unshadowed = water_source(false);
    assert_eq!(
        shadow_response::specialize(&unshadowed, key, false),
        unshadowed
    );
    body.material.shadow_response = Some(SceneWaterShadowResponse {
        diffuse_floor_micro: 600_000,
        ..Default::default()
    });
    assert_eq!(
        terms::mask(&[body.clone()]),
        shadow_response::SPECIALIZATION
    );
    assert_eq!(terms::uniforms(&body, 0)[31].to_bits(), 0.0f32.to_bits());
}
