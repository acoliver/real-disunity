//! Oracle tests for the `specular_disabled` shading path.
//!
//! Every check runs against both assembled sources that carry the shared
//! lighting model, `ENVIRONMENT_WGSL` and `TERRAIN_WGSL`, across the
//! specular-convention override matrix, mirroring `lighting_terms_tests.rs`.
//! The compute harness reads back one `vec4`, so each quantity is its own
//! evaluation.

use super::gpu_math_tests::{configured_frame, evaluate_source};
use crate::device::GpuContext;
use worldrunner_render_lighting::ExposureOwnership;
use worldrunner_render_plan::{SceneDirectDiffuse, SceneSpecularOcclusion};

/// Shared inputs: a +Z surface facing the frame's sun, roughness 0.25, dielectric,
/// ambient occlusion 0.4.
const SURFACE: &str = "vec3(0.0), vec3(0.0, 0.0, 1.0), vec3(0.3, 0.5, 0.7), vec3(0.25, 0.0, 0.4)";

fn lambert(term: &str) -> String {
    format!(
        "@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(1) fn evaluate_math() {{
    let terms = scene_lambert_lighting({SURFACE}, SceneSurfaceVisibility(1.0, 1.0, 1.0, 1.0));
    result[0] = vec4(terms.{term}, 1.0);
}}"
    )
}

fn stock(term: &str) -> String {
    format!(
        "@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(1) fn evaluate_math() {{
    let terms = scene_surface_lighting_with_visibility({SURFACE}, vec3(0.04),
        SceneSurfaceVisibility(1.0, 1.0, 1.0, 1.0));
    result[0] = vec4(terms.{term}, 1.0);
}}"
    )
}

fn frame(
    occlusion: SceneSpecularOcclusion,
    diffuse: SceneDirectDiffuse,
) -> crate::frame::FrameUniform {
    let mut frame = configured_frame(ExposureOwnership::SceneLinear(1.0));
    frame.specular_convention.occlusion = occlusion;
    frame.specular_convention.direct_diffuse = diffuse;
    frame
}

fn conventions() -> [(SceneSpecularOcclusion, SceneDirectDiffuse); 4] {
    [
        (
            SceneSpecularOcclusion::default(),
            SceneDirectDiffuse::default(),
        ),
        (
            SceneSpecularOcclusion::default(),
            SceneDirectDiffuse::LambertianPrepared,
        ),
        (
            SceneSpecularOcclusion::RoughnessAware,
            SceneDirectDiffuse::default(),
        ),
        (
            SceneSpecularOcclusion::RoughnessAware,
            SceneDirectDiffuse::LambertianPrepared,
        ),
    ]
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|v| v.to_bits()).collect()
}

#[test]
fn lambert_direct_diffuse_is_albedo_over_pi_times_the_sun_without_fresnel() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    // The oracle reads the sun from the frame inside the shader, so the check does
    // not depend on the fixture's light constants. Occlusion stays at the default
    // convention, where direct diffuse carries no ambient-occlusion factor.
    for (diffuse, lobe) in [
        (SceneDirectDiffuse::default(), "(1.0 / PI)"),
        (SceneDirectDiffuse::LambertianPrepared, "1.0"),
    ] {
        let entry = format!(
            "@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(1) fn evaluate_math() {{
    let terms = scene_lambert_lighting({SURFACE}, SceneSurfaceVisibility(1.0, 1.0, 1.0, 1.0));
    let no_l = clamp(dot(vec3(0.0, 0.0, 1.0), rd_toward_light(frame.sun_direction.xyz, false)), 0.0, 1.0);
    let want = vec3(0.3, 0.5, 0.7) * {lobe} * frame.sun_irradiance.rgb * no_l;
    result[0] = vec4(terms.direct_diffuse, want.r);
}}"
        );
        for source in [super::ENVIRONMENT_WGSL, super::TERRAIN_WGSL] {
            let frame = frame(SceneSpecularOcclusion::default(), diffuse);
            let values = evaluate_source(&context, source, &entry, Some(&frame), None);
            assert!(values[3] > 0.0, "the fixture sun must light the surface");
            assert!(
                (values[0] - values[3]).abs() <= values[3] * 1e-6,
                "{diffuse:?}: {} vs {}",
                values[0],
                values[3]
            );
        }
    }
}

#[test]
fn lambert_ambient_diffuse_is_bit_equal_to_the_stock_ambient() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    for source in [super::ENVIRONMENT_WGSL, super::TERRAIN_WGSL] {
        for (occlusion, diffuse) in conventions() {
            let frame = frame(occlusion, diffuse);
            let ours = evaluate_source(
                &context,
                source,
                &lambert("ambient_diffuse"),
                Some(&frame),
                None,
            );
            let theirs = evaluate_source(
                &context,
                source,
                &stock("ambient_diffuse"),
                Some(&frame),
                None,
            );
            assert!(
                theirs[..3].iter().any(|v| *v > 0.0),
                "the fixture ambient must be lit"
            );
            assert_eq!(
                bits(&ours[..3]),
                bits(&theirs[..3]),
                "ambient differs under {occlusion:?} {diffuse:?}"
            );
        }
    }
}

#[test]
fn lambert_drops_sun_and_environment_specular_that_stock_keeps() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let source = super::ENVIRONMENT_WGSL.replace(
        "vec3<f32>(0.0); /* SCENE_ENVIRONMENT */",
        "vec3<f32>(0.2, 0.3, 0.4);",
    );
    for (occlusion, diffuse) in conventions() {
        let frame = frame(occlusion, diffuse);
        for term in ["sun_specular", "environment_specular"] {
            let theirs = evaluate_source(&context, &source, &stock(term), Some(&frame), None);
            assert!(
                theirs[..3].iter().any(|v| *v > 0.0),
                "stock {term} must be nonzero for the check to mean anything"
            );
            let ours = evaluate_source(&context, &source, &lambert(term), Some(&frame), None);
            assert_eq!(
                bits(&ours[..3]),
                vec![0_u32; 3],
                "{term} under {occlusion:?} {diffuse:?}"
            );
        }
    }
}

#[test]
fn lambert_direct_diffuse_scales_with_no_l() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    // A normal tilted 36.87 degrees off the sun axis gives no_l = 0.8; the direct
    // term must be the facing value scaled by exactly that cosine.
    let entry = r"
@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(1) fn evaluate_math() {
    let light = rd_toward_light(frame.sun_direction.xyz, false);
    let tilted = normalize(vec3(0.6, 0.0, 0.8));
    let visible = SceneSurfaceVisibility(1.0, 1.0, 1.0, 1.0);
    let facing = scene_lambert_lighting(vec3(0.0), light,
        vec3(0.3, 0.5, 0.7), vec3(0.25, 0.0, 0.4), visible);
    let leaning = scene_lambert_lighting(vec3(0.0), tilted,
        vec3(0.3, 0.5, 0.7), vec3(0.25, 0.0, 0.4), visible);
    result[0] = vec4(leaning.direct_diffuse / facing.direct_diffuse, dot(tilted, light));
}";
    for (occlusion, diffuse) in conventions() {
        let frame = frame(occlusion, diffuse);
        let values = evaluate_source(&context, super::ENVIRONMENT_WGSL, entry, Some(&frame), None);
        assert!(values[3] > 0.0 && values[3] < 1.0, "{values:?}");
        // Roughness-aware occlusion folds no_l into the AO term, so only the default
        // convention scales by the bare cosine.
        if occlusion == SceneSpecularOcclusion::default() {
            assert!(
                values[..3].iter().all(|v| (v - values[3]).abs() <= 1e-6),
                "{occlusion:?} {diffuse:?}: {values:?}"
            );
        }
    }
}
