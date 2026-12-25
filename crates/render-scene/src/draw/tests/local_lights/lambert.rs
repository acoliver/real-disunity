//! End-to-end shading checks for `SceneSurfaceShading::LambertWithoutSpecular`.
//!
//! The quad is the smoke configuration: wound counter-clockwise seen from above so
//! the camera at `pose()` reads its front face, while its authored normal points
//! away from that camera, so every light that reaches it does so from behind the
//! surface. The scene is dark, which makes the centre sample a direct read of the
//! local light term alone.

use super::*;
use crate::offscreen::LinearRgbaImage;
use worldrunner_render_plan::{SceneBlend, SceneBlendKind, SceneSurfaceShading, SceneVertex};

const MODES: [SceneAlphaMode; 2] = [
    SceneAlphaMode::Opaque,
    SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight)),
];

fn lambert_material(alpha: SceneAlphaMode) -> SceneMaterial {
    material(alpha, false).with_surface_shading(SceneSurfaceShading::LambertWithoutSpecular)
}

/// The quad with its authored normal pointing down, away from the camera that
/// stands above and south of it.
fn backlit_quad() -> SceneMesh {
    let half = 1_000;
    let vertex = |position: [i64; 3], texcoord: [i64; 2]| SceneVertex {
        tangent_micro: None,
        position_millimeters: position,
        normal_micro: [0, 0, -MICRO],
        texcoord_micro: texcoord,
    };
    SceneMesh::new(vec![
        SceneMeshLod::new(
            0,
            vec![
                vertex([-half, -half, 0], [0, 0]),
                vertex([half, -half, 0], [MICRO, 0]),
                vertex([half, half, 0], [MICRO, MICRO]),
                vertex([-half, half, 0], [0, MICRO]),
            ],
            vec![0, 1, 2, 0, 2, 3],
            None,
        )
        .expect("the fixture quad is a valid level"),
    ])
    .expect("a one-level chain is valid")
}

fn backlit_lamp(position_millimeters: [i64; 3], specular_scale_micro: u32) -> SceneLocalLightParts {
    SceneLocalLightParts {
        position_millimeters,
        range_millimeters: 4000,
        intensity_micro: 1_000_000,
        decay_micro: 2_000_000,
        specular_scale_micro,
        ..local([1_000_000, 0, 0])
    }
}

fn backlit_scene(material: &SceneMaterial, light: &SceneLocalLightParts) -> RenderScene {
    dark_scene_with(
        material,
        backlit_quad(),
        vec![placement(SceneTransform::IDENTITY)],
        light_set([*light]),
    )
}

fn capture(context: &GpuContext, scene: &RenderScene) -> [f32; 4] {
    let image: LinearRgbaImage = super::linear_hdr::linear_capture(context, scene);
    super::linear_hdr::center(&image)
}

fn millimeters_to_meters(component: i64) -> f64 {
    f64::from(i32::try_from(component).expect("fixture positions fit in i32")) / 1000.0
}

/// `max(1 - (d / range)^4, 0)^2 * d^-2 * cos(angle to +Z) / PI`, evaluated in f64
/// from the integer light position. The camera looks along the 45-degree diagonal,
/// so a light on that diagonal puts the half vector exactly on the surface normal.
fn lambert_lobe(position_millimeters: [i64; 3]) -> f64 {
    let range = 4.0_f64;
    let meters = position_millimeters.map(millimeters_to_meters);
    let distance = meters
        .into_iter()
        .map(|axis| axis * axis)
        .sum::<f64>()
        .sqrt();
    let cos = -millimeters_to_meters(position_millimeters[2]) / distance;
    let ratio = distance / range;
    (1.0 - ratio.powi(4)).max(0.0).powi(2) * distance.powf(-2.0) * cos / std::f64::consts::PI
}

#[test]
fn backlit_lambert_matches_albedo_radiance_ndotl_over_pi() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    // The light straight behind the quad gives no_l = 1. The diagonal light at
    // [0, 1414, -1414] is the degenerate half-vector case the specular highlight
    // peaks behind the surface.
    let behind = backlit_lamp([0, 0, -2000], 1_000_000);
    let diagonal = backlit_lamp([0, 1414, -1414], 1_000_000);
    let want = lambert_lobe([0, 0, -2000]) + lambert_lobe([0, 1414, -1414]);
    for alpha in MODES {
        let scene = dark_scene_with(
            &lambert_material(alpha),
            backlit_quad(),
            vec![placement(SceneTransform::IDENTITY)],
            light_set([behind, diagonal]),
        );
        let [red, green, blue, _] = capture(&context, &scene);
        assert!(
            (f64::from(red) - want).abs() <= want * 0.001,
            "{alpha:?}: {red} vs {want}"
        );
        assert_eq!(
            [green, blue].map(f32::to_bits),
            [0.0, 0.0].map(f32::to_bits),
            "{alpha:?}"
        );
    }
}

#[test]
fn front_light_gives_zero_for_lambert() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    // The light on the camera side of the surface: no_l is zero, so the Lambert
    // term is exactly nothing.
    for alpha in MODES {
        let material = lambert_material(alpha);
        let light = backlit_lamp([0, 0, 2000], 1_000_000);
        let scene = backlit_scene(&material, &light);
        let [red, green, blue, _] = capture(&context, &scene);
        assert_eq!(
            [red, green, blue].map(f32::to_bits),
            [0.0, 0.0, 0.0].map(f32::to_bits),
            "{alpha:?}"
        );
    }
}

#[test]
fn lambert_has_no_specular_but_stock_does() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut shares = Vec::new();
    for alpha in MODES {
        // Same scene and light, only the light's specular scale differs.
        let scene_at = |material: &SceneMaterial, specular_scale_micro| {
            let light = backlit_lamp([0, 0, -2000], specular_scale_micro);
            backlit_scene(material, &light)
        };
        let centre = |material: &SceneMaterial, specular_scale_micro| {
            let context = context();
            capture(&context, &scene_at(material, specular_scale_micro))
        };
        let lambert = lambert_material(alpha);
        let scaled = centre(&lambert, 16_000_000);
        let unscaled = centre(&lambert, 0);
        assert_eq!(
            scaled.map(f32::to_bits),
            unscaled.map(f32::to_bits),
            "{alpha:?}: the specular scale must not touch a Lambert material"
        );
        let stock = material(alpha, false);
        let scaled = centre(&stock, 16_000_000);
        let unscaled = centre(&stock, 0);
        let absolute = scaled[0] - unscaled[0];
        assert!(
            absolute > 1e-3,
            "{alpha:?}: the stock specular share is {absolute}, expected over 1e-3"
        );
        // The highlight's share of the centre sample with the light behind the surface.
        shares.push(absolute / scaled[0]);
    }
    // Opaque and blended surfaces share one lighting path, so the stock highlight
    // takes the same share of the sample in both.
    assert_eq!(
        shares[0].to_bits(),
        shares[1].to_bits(),
        "stock shares differ by alpha mode: {shares:?}"
    );
    assert!(shares[0] > 0.0 && shares[0] < 1.0, "{shares:?}");
}
