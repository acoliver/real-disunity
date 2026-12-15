//! End-to-end checks for `SceneSurfaceShading::Lambert` in the local-light walker.
//!
//! The stock quad lies in the z = 0 plane under a camera at (0, -2, 2) aimed at its
//! centre, so the centre sample sees N.V = cos 45 degrees. With the light's specular
//! scale at zero the sample is the diffuse lobe alone; geometry and attenuation are
//! the same for both shadings, so the Lambert-to-stock ratio is
//! `1 / (1 - F)` exactly, and the highlight is unchanged.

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

/// The stock weight `1 / (1 - F)` removed from the Lambert lobe, for the centre sample.
fn want(light: [f64; 3]) -> f64 {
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
    let vo_h = dot(view, half);
    let schlick = |u: f64| (1.0 - u).powi(5);
    1.0 / (1.0 - (0.04 + 0.96 * schlick(vo_h)))
}

#[test]
fn lambert_diffuse_carries_no_fresnel_weight() {
    let _session = crate::test_support::SceneTestSession::acquire();
    // A mirror light and a grazing light span the angle range the models disagree over.
    for alpha in MODES {
        for roughness_micro in [1_000_000, 250_000] {
            let stock = dielectric(alpha, roughness_micro);
            let lambert = stock.with_surface_shading(SceneSurfaceShading::Lambert);
            for position in [[0, 1414, 1414], [0, 2000, 300]] {
                let light = lamp(position, 0);
                let [stock_red, ..] = centre(&stock, light);
                let [lambert_red, ..] = centre(&lambert, light);
                assert!(stock_red > 0.0, "{alpha:?}: the lamp must light the centre");
                let ratio = f64::from(lambert_red) / f64::from(stock_red);
                let want = want(position.map(|c| f64::from(i32::try_from(c).unwrap())));
                assert!(
                    (ratio - want).abs() <= want * 0.005,
                    "{alpha:?} roughness {roughness_micro} light {position:?}: {ratio} vs {want}"
                );
            }
        }
    }
}

#[test]
fn lambert_keeps_the_stock_highlight() {
    let _session = crate::test_support::SceneTestSession::acquire();
    // The highlight is the sample at a large specular scale minus the sample at zero;
    // Lambert changes only the diffuse part, so the difference is unchanged.
    for alpha in MODES {
        let stock = dielectric(alpha, 200_000);
        let lambert = stock.with_surface_shading(SceneSurfaceShading::Lambert);
        let highlight = |material: &SceneMaterial| {
            f64::from(centre(material, lamp([0, 1414, 1414], 4_000_000))[0])
                - f64::from(centre(material, lamp([0, 1414, 1414], 0))[0])
        };
        let (ours, theirs) = (highlight(&lambert), highlight(&stock));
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
