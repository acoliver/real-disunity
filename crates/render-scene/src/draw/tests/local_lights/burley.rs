//! End-to-end checks for `SceneSurfaceShading::Burley` in the local-light walker.
//!
//! The stock quad lies in the z = 0 plane under a camera at (0, -2, 2) aimed at its
//! centre, so the centre sample sees N.V = cos 45 degrees. With the light's specular
//! scale at zero the sample is the diffuse lobe alone; geometry and attenuation are
//! the same for both shadings, so the Burley-to-stock ratio is Godot's
//! `FdV * FdL / (1 - F)` exactly.

use super::*;
use worldrunner_render_plan::{SceneBlend, SceneBlendKind, SceneSurfaceShading};

const MODES: [SceneAlphaMode; 2] = [
    SceneAlphaMode::Opaque,
    SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight)),
];

fn dielectric(alpha: SceneAlphaMode, roughness_micro: u32) -> SceneMaterial {
    SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro,
        metalness_micro: 0,
        alpha_mode: alpha,
        double_sided: false,
    })
    .expect("the fixture material carries in-range scalars")
}

fn lamp(position_millimeters: [i64; 3], specular_scale_micro: u32) -> SceneLocalLightParts {
    SceneLocalLightParts {
        position_millimeters,
        range_millimeters: 4000,
        intensity_micro: 1_000_000,
        decay_micro: 2_000_000,
        specular_scale_micro,
        ..local([1_000_000, 1_000_000, 1_000_000])
    }
}

fn centre(material: &SceneMaterial, light: SceneLocalLightParts) -> [f32; 4] {
    let context = context();
    let scene = dark_scene_with(
        material,
        quad(),
        vec![placement(SceneTransform::IDENTITY)],
        light_set([light]),
    );
    let image = super::linear_hdr::linear_capture(&context, &scene);
    super::linear_hdr::center(&image)
}

/// Godot's Burley factor over the stock weight 1 - F, for the centre sample.
fn want(light: [f64; 3], roughness: f64) -> f64 {
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        v.map(|c| c / l)
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let view = norm([0.0, -2.0, 2.0]);
    let toward = norm(light);
    let half = norm([
        view[0] + toward[0],
        view[1] + toward[1],
        view[2] + toward[2],
    ]);
    let (no_v, no_l, vo_h) = (view[2], toward[2], dot(view, half));
    let schlick = |u: f64| (1.0 - u).powi(5);
    let fd90_minus_1 = 2.0 * vo_h * vo_h * roughness - 0.5;
    let burley = (1.0 + fd90_minus_1 * schlick(no_v)) * (1.0 + fd90_minus_1 * schlick(no_l));
    burley / (1.0 - (0.04 + 0.96 * schlick(vo_h)))
}

#[test]
fn burley_diffuse_matches_godot_for_steep_and_grazing_lights() {
    let _session = crate::test_support::SceneTestSession::acquire();
    // Grazing light and low roughness pull Burley well below the stock lobe; the
    // mirror light and full roughness lift it slightly above.
    for alpha in MODES {
        for (roughness_micro, roughness) in [(1_000_000, 1.0), (250_000, 0.25)] {
            let stock = dielectric(alpha, roughness_micro);
            let burley = stock.with_surface_shading(SceneSurfaceShading::Burley);
            for position in [[0, 1414, 1414], [0, 2000, 300]] {
                let light = lamp(position, 0);
                let [stock_red, ..] = centre(&stock, light);
                let [burley_red, ..] = centre(&burley, light);
                assert!(stock_red > 0.0, "{alpha:?}: the lamp must light the centre");
                let ratio = f64::from(burley_red) / f64::from(stock_red);
                let want = want(
                    position.map(|c| f64::from(i32::try_from(c).unwrap())),
                    roughness,
                );
                assert!(
                    (ratio - want).abs() <= want * 0.005,
                    "{alpha:?} roughness {roughness} light {position:?}: {ratio} vs {want}"
                );
            }
        }
    }
}

#[test]
fn burley_keeps_the_stock_highlight() {
    let _session = crate::test_support::SceneTestSession::acquire();
    // The highlight is the sample at a large specular scale minus the sample at zero;
    // Burley changes only the diffuse part, so the difference is unchanged.
    for alpha in MODES {
        let stock = dielectric(alpha, 200_000);
        let burley = stock.with_surface_shading(SceneSurfaceShading::Burley);
        let highlight = |material: &SceneMaterial| {
            f64::from(centre(material, lamp([0, 1414, 1414], 4_000_000))[0])
                - f64::from(centre(material, lamp([0, 1414, 1414], 0))[0])
        };
        let (ours, theirs) = (highlight(&burley), highlight(&stock));
        assert!(theirs > 0.0, "{alpha:?}");
        assert!(
            (ours - theirs).abs() <= theirs * 0.001,
            "{alpha:?}: {ours} vs {theirs}"
        );
    }
}

#[test]
fn standard_shading_is_bit_identical_to_an_explicit_standard() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for alpha in MODES {
        let stock = material(alpha, false);
        let explicit = stock.with_surface_shading(SceneSurfaceShading::Standard);
        let light = lamp([0, 1414, 1414], 1_000_000);
        assert_eq!(
            centre(&stock, light).map(f32::to_bits),
            centre(&explicit, light).map(f32::to_bits),
            "{alpha:?}"
        );
    }
}
