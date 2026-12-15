//! Oracle tests for the Burley diffuse model on the sun path.
//!
//! Every check runs against both assembled sources that carry the shared lighting
//! model, `ENVIRONMENT_WGSL` and `TERRAIN_WGSL`. The compute harness reads back one
//! `vec4`, so each quantity is its own evaluation; the Burley factor is recomputed
//! in Rust from the dot products the shader reports.

use super::gpu_math_tests::{configured_frame, evaluate_source};
use crate::device::GpuContext;
use worldrunner_render_lighting::ExposureOwnership;
use worldrunner_render_plan::{SceneDirectDiffuse, SceneSpecularOcclusion};

/// A +Z surface facing the frame's sun, roughness 0.25, dielectric, occlusion 0.4.
const SURFACE: &str = "vec3(0.0), vec3(0.0, 0.0, 1.0), vec3(0.3, 0.5, 0.7), vec3(0.25, 0.0, 0.4)";
const ROUGHNESS: f64 = 0.25;
const VISIBILITY: &str = "SceneSurfaceVisibility(1.0, 1.0, 1.0, 1.0)";

fn model(model: &str, term: &str) -> String {
    format!(
        "@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(1) fn evaluate_math() {{
    let terms = scene_surface_lighting_with_model({SURFACE}, vec3(0.04), {VISIBILITY}, {model});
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

/// Godot's Burley factor `FdV * FdL` divided by the stock diffuse weight `1 - F`.
fn burley_over_stock(no_v: f64, no_l: f64, vo_h: f64) -> f64 {
    let fd90_minus_1 = 2.0 * vo_h * vo_h * ROUGHNESS - 0.5;
    let schlick = |u: f64| (1.0 - u).powi(5);
    let burley = (1.0 + fd90_minus_1 * schlick(no_v)) * (1.0 + fd90_minus_1 * schlick(no_l));
    burley / (1.0 - (0.04 + 0.96 * schlick(vo_h)))
}

#[test]
fn standard_model_is_bit_equal_to_the_stock_entry() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let stock = |term: &str| {
        format!(
            "@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(1) fn evaluate_math() {{
    let terms = scene_surface_lighting_with_visibility({SURFACE}, vec3(0.04), {VISIBILITY});
    result[0] = vec4(terms.{term}, 1.0);
}}"
        )
    };
    for source in [super::ENVIRONMENT_WGSL, super::TERRAIN_WGSL] {
        for (occlusion, diffuse) in conventions() {
            let frame = frame(occlusion, diffuse);
            for term in ["color", "direct_diffuse", "sun_specular"] {
                let ours = evaluate_source(
                    &context,
                    source,
                    &model("SCENE_DIFFUSE_STANDARD", term),
                    Some(&frame),
                    None,
                );
                let theirs = evaluate_source(&context, source, &stock(term), Some(&frame), None);
                assert_eq!(
                    bits(&ours[..3]),
                    bits(&theirs[..3]),
                    "{term} {occlusion:?} {diffuse:?}"
                );
            }
        }
    }
}

#[test]
fn burley_direct_diffuse_follows_godots_formula_without_fresnel() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let dots = "@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(1) fn evaluate_math() {
    let normal = vec3(0.0, 0.0, 1.0);
    let view = normalize(frame.camera_position.xyz - vec3(0.0));
    let light = rd_toward_light(frame.sun_direction.xyz, false);
    let half_vector = normalize(view + light);
    result[0] = vec4(clamp(dot(normal, view), 1e-4, 1.0), clamp(dot(normal, light), 0.0, 1.0),
        clamp(dot(view, half_vector), 0.0, 1.0), 0.0);
}";
    for source in [super::ENVIRONMENT_WGSL, super::TERRAIN_WGSL] {
        let frame = frame(
            SceneSpecularOcclusion::default(),
            SceneDirectDiffuse::default(),
        );
        let d = evaluate_source(&context, source, dots, Some(&frame), None);
        let [no_v, no_l, vo_h] = [d[0], d[1], d[2]].map(f64::from);
        assert!(no_l > 0.0, "the fixture sun must light the surface");
        let burley = evaluate_source(
            &context,
            source,
            &model("SCENE_DIFFUSE_BURLEY", "direct_diffuse"),
            Some(&frame),
            None,
        );
        let stock = evaluate_source(
            &context,
            source,
            &model("SCENE_DIFFUSE_STANDARD", "direct_diffuse"),
            Some(&frame),
            None,
        );
        let want = burley_over_stock(no_v, no_l, vo_h);
        for channel in 0..3 {
            let ratio = f64::from(burley[channel]) / f64::from(stock[channel]);
            assert!(
                (ratio - want).abs() <= want * 1e-5,
                "channel {channel}: ratio {ratio} vs Godot Burley {want}"
            );
        }
    }
}

#[test]
fn burley_leaves_specular_and_ambient_untouched() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    for source in [super::ENVIRONMENT_WGSL, super::TERRAIN_WGSL] {
        for (occlusion, diffuse) in conventions() {
            let frame = frame(occlusion, diffuse);
            for term in ["sun_specular", "ambient_diffuse", "environment_specular"] {
                let ours = evaluate_source(
                    &context,
                    source,
                    &model("SCENE_DIFFUSE_BURLEY", term),
                    Some(&frame),
                    None,
                );
                let theirs = evaluate_source(
                    &context,
                    source,
                    &model("SCENE_DIFFUSE_STANDARD", term),
                    Some(&frame),
                    None,
                );
                assert_eq!(
                    bits(&ours[..3]),
                    bits(&theirs[..3]),
                    "{term} {occlusion:?} {diffuse:?}"
                );
            }
        }
    }
}

#[test]
fn burley_under_the_prepared_convention_is_the_prepared_albedo() {
    // The prepared convention hands direct diffuse the albedo itself; neither model
    // applies a lobe then, so both entries agree bit for bit.
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    for source in [super::ENVIRONMENT_WGSL, super::TERRAIN_WGSL] {
        let frame = frame(
            SceneSpecularOcclusion::default(),
            SceneDirectDiffuse::LambertianPrepared,
        );
        let burley = evaluate_source(
            &context,
            source,
            &model("SCENE_DIFFUSE_BURLEY", "direct_diffuse"),
            Some(&frame),
            None,
        );
        let stock = evaluate_source(
            &context,
            source,
            &model("SCENE_DIFFUSE_STANDARD", "direct_diffuse"),
            Some(&frame),
            None,
        );
        assert_eq!(bits(&burley[..3]), bits(&stock[..3]));
    }
}
