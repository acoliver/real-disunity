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
    model_for(SURFACE, 0.04, model, term)
}

/// The sun terms of one surface, written as the arguments the lighting entry takes.
fn model_for(surface: &str, dielectric_f0: f64, model: &str, term: &str) -> String {
    format!(
        "@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(1) fn evaluate_math() {{
    let terms = scene_surface_lighting_with_model({surface}, vec3({dielectric_f0}), {VISIBILITY}, {model});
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

/// A sun at 80 degrees from the normal with the camera on the opposite side, so
/// N.L = N.V = sin 10 degrees and V.H = sin 10 degrees: the Fresnel term is mostly
/// its grazing end and the difference between the two f90 values is large.
fn grazing_frame() -> crate::frame::FrameUniform {
    let mut frame = frame(
        SceneSpecularOcclusion::default(),
        SceneDirectDiffuse::default(),
    );
    let (sin, cos) = 80.0_f32.to_radians().sin_cos();
    frame.sun_direction = glam::Vec3::new(sin, 0.0, cos);
    frame.camera_position = glam::Vec3::new(-sin, 0.0, cos);
    frame
}

/// V.H at the surface of `SURFACE` under `frame`, as the shader clamps it.
fn view_dot_half(context: &GpuContext, source: &str, frame: &crate::frame::FrameUniform) -> f64 {
    let probe = "@group(0) @binding(1) var<storage, read_write> result: array<vec4<f32>>;
@compute @workgroup_size(1) fn evaluate_math() {
    let view = normalize(frame.camera_position.xyz - vec3(0.0));
    let light = rd_toward_light(frame.sun_direction.xyz, false);
    let half_vector = normalize(view + light);
    result[0] = vec4(clamp(dot(view, half_vector), 0.0, 1.0), 0.0, 0.0, 0.0);
}";
    f64::from(evaluate_source(context, source, probe, Some(frame), None)[0])
}

/// Godot's direct-light Fresnel over the stock Fresnel for a grey `f0`. Both share the
/// distribution, visibility and sun terms, so this is also the ratio of the sun
/// specular terms. Godot: f90 = clamp(dot(f0, 50 * 0.33), metallic, 1).
fn godot_fresnel_over_stock(f0: f64, metalness: f64, vo_h: f64) -> f64 {
    let f90 = (3.0 * 16.5 * f0).clamp(metalness, 1.0);
    let t5 = (1.0 - vo_h).powi(5);
    (f0 + (f90 - f0) * t5) / (f0 + (1.0 - f0) * t5)
}

/// Each case is a surface, the dielectric f0 handed to the lighting entry, and the
/// grey f0 and metalness Godot's formula sees.
const FRESNEL_CASES: [(&str, f64, f64, f64); 3] = [
    // SPECULAR 0.32: f0 = 0.16 * 0.32^2, so f90 = 49.5 * f0 = 0.811 stays under the clamp.
    (SURFACE, 0.016_384, 0.016_384, 0.0),
    // A dark metal: f0 = mix(0.04, 0.01, 0.9) = 0.013 puts 49.5 * f0 under the metalness,
    // so the lower clamp bound decides f90.
    (
        "vec3(0.0), vec3(0.0, 0.0, 1.0), vec3(0.01), vec3(0.25, 0.9, 0.4)",
        0.04,
        0.013,
        0.9,
    ),
    // SPECULAR 0.5: 49.5 * f0 = 1.98 clamps to 1, which is the stock Fresnel.
    (SURFACE, 0.04, 0.04, 0.0),
];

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
fn burley_leaves_ambient_and_environment_untouched() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    for source in [super::ENVIRONMENT_WGSL, super::TERRAIN_WGSL] {
        for (occlusion, diffuse) in conventions() {
            let frame = frame(occlusion, diffuse);
            for term in ["ambient_diffuse", "environment_specular"] {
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
fn burley_sun_specular_uses_godots_f90_fresnel() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    for source in [super::ENVIRONMENT_WGSL, super::TERRAIN_WGSL] {
        for (occlusion, diffuse) in conventions() {
            let mut frame = grazing_frame();
            frame.specular_convention.occlusion = occlusion;
            frame.specular_convention.direct_diffuse = diffuse;
            let vo_h = view_dot_half(&context, source, &frame);
            assert!(
                vo_h < 0.2,
                "the fixture must view the light at a grazing half vector"
            );
            for (surface, dielectric, f0, metalness) in FRESNEL_CASES {
                let ours = evaluate_source(
                    &context,
                    source,
                    &model_for(surface, dielectric, "SCENE_DIFFUSE_BURLEY", "sun_specular"),
                    Some(&frame),
                    None,
                );
                let stock = evaluate_source(
                    &context,
                    source,
                    &model_for(
                        surface,
                        dielectric,
                        "SCENE_DIFFUSE_STANDARD",
                        "sun_specular",
                    ),
                    Some(&frame),
                    None,
                );
                let want = godot_fresnel_over_stock(f0, metalness, vo_h);
                for channel in 0..3 {
                    assert!(stock[channel] > 0.0, "the stock highlight must be lit");
                    let ratio = f64::from(ours[channel]) / f64::from(stock[channel]);
                    assert!(
                        (ratio - want).abs() <= want * 1e-5,
                        "f0 {f0} metalness {metalness} channel {channel} {occlusion:?} {diffuse:?}: ratio {ratio} vs Godot {want}"
                    );
                }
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
