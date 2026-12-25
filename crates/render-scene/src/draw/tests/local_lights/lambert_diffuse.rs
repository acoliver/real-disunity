//! End-to-end checks for `SceneSurfaceShading::Lambert` in the local-light walker.
//!
//! The stock quad lies in the z = 0 plane under a camera at (0, -2, 2) aimed at its
//! centre, so the centre sample sees N.V = cos 45 degrees. With the light's specular
//! scale at zero the sample is the diffuse lobe alone; geometry and attenuation are
//! the same for both shadings, so the Lambert-to-stock ratio is
//! `1 / (1 - F)` exactly. The highlight keeps the stock distribution and visibility
//! and takes Godot's f90 Fresnel.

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

/// Godot's direct-light Fresnel over the stock Fresnel at the centre sample, for a
/// grey `f0 = 0.16 * specular^2`: Godot's f90 is `clamp(dot(f0, 50 * 0.33), 0, 1)`.
/// Highlight geometry is shared, so this is also the ratio of the highlights.
fn godot_fresnel_over_stock(light: [f64; 3], specular: f64) -> f64 {
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        v.map(|c| c / l)
    };
    let view = norm([0.0, -2.0, 2.0]);
    let toward = norm(light);
    let half = norm([
        view[0] + toward[0],
        view[1] + toward[1],
        view[2] + toward[2],
    ]);
    let vo_h = view[0] * half[0] + view[1] * half[1] + view[2] * half[2];
    let f0 = 0.16 * specular * specular;
    let f90 = (3.0 * 16.5 * f0).clamp(0.0, 1.0);
    let t5 = (1.0 - vo_h).powi(5);
    (f0 + (f90 - f0) * t5) / (f0 + (1.0 - f0) * t5)
}

#[test]
fn lambert_highlight_follows_godots_f90_fresnel() {
    let _session = crate::test_support::SceneTestSession::acquire();
    // The highlight is the sample at a large specular scale minus the sample at zero;
    // the shading changes only the Fresnel weight of that lobe. SPECULAR 0.5 has
    // f90 clamped to 1, so it matches stock; 0.32 has f90 = 0.811 and falls below it,
    // most at the grazing light where the Fresnel term is near its end.
    for alpha in MODES {
        for (specular_micro, specular) in [(500_000, 0.5), (320_000, 0.32)] {
            for (position, roughness_micro, scale_micro) in [
                ([0, 1414, 1414], 200_000, 4_000_000),
                ([0, 2000, 150], 500_000, 16_000_000),
            ] {
                let stock = dielectric(alpha, roughness_micro)
                    .with_specular_micro(specular_micro)
                    .unwrap();
                let shaded = stock.with_surface_shading(SceneSurfaceShading::Lambert);
                let highlight = |material: &SceneMaterial| {
                    f64::from(centre(material, lamp(position, scale_micro))[0])
                        - f64::from(centre(material, lamp(position, 0))[0])
                };
                let (ours, theirs) = (highlight(&shaded), highlight(&stock));
                assert!(theirs > 0.0, "{alpha:?}");
                let ratio = ours / theirs;
                let want = godot_fresnel_over_stock(
                    position.map(|c| f64::from(i32::try_from(c).unwrap())),
                    specular,
                );
                assert!(
                    (ratio - want).abs() <= want * 0.005,
                    "{alpha:?} specular {specular} light {position:?}: {ratio} vs Godot {want}"
                );
            }
        }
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
