use super::*;
use worldrunner_render_plan::{SceneAmbientOcclusion, SceneMaterialFeatures, SceneTint};

#[test]
fn zero_light_hdr_emission_is_independent_of_material_and_instance_tint() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let pipelines = ScenePipelines::new(
        context.device(),
        ScenePipelineOptions::new(TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    let tint = SceneTint::new([500_000, 1_000_000, 750_000]).unwrap();
    for (geometry, billboard) in [("mesh", false), ("card", true)] {
        let (base, lit_frame) = lit_mask_scene(billboard, half::f16::from_f32(0.5));
        let effects = base.effects().cloned();
        let resources = base.resources();
        let material = resources.materials()[0]
            .with_features(SceneMaterialFeatures {
                tint,
                ambient_occlusion: SceneAmbientOcclusion::UNOCCLUDED,
                wind: None,
                layer: None,
                translucency: None,
            })
            .unwrap();
        let material_tinted = base
            .with_resources(
                SceneResources::new(resources.textures().to_vec(), vec![material]).unwrap(),
                base.geometry().clone(),
                effects.clone(),
            )
            .unwrap();
        let instance_tinted = base
            .with_objects_and_effects(vec![base.geometry().objects()[0].with_tint(tint)], effects)
            .unwrap();
        let dark_frame = without_lighting(lit_frame);
        for (case, source, lit_expected) in [
            ("untinted", &base, LIT_PLUS_EMISSION),
            ("material tint", &material_tinted, [1.375, 0.6875, 0.375]),
            ("instance tint", &instance_tinted, [1.375, 0.6875, 0.375]),
        ] {
            // The center must write depth and exactly half of the authored HDR emission.
            // Restoring ambient light confirms that each tint affects the lit albedo.
            for (lighting, frame, expected) in [
                ("zero light", &dark_frame, [1.25, 0.3125, 0.0]),
                ("ambient light", &lit_frame, lit_expected),
            ] {
                let rgb =
                    center_hdr_rgb(&context, &draw_forward(&context, source, frame, &pipelines));
                assert_eq!(
                    rgb.map(f32::to_bits),
                    expected.map(f32::to_bits),
                    "{geometry}, {case}, {lighting}: expected {expected:?}, got {rgb:?}"
                );
            }
        }
    }
}
