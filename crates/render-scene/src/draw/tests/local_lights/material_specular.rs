//! End-to-end checks for `SceneMaterial::with_specular_micro`, Godot's `SPECULAR`.
//!
//! The stock quad faces the camera, which looks along the 45-degree diagonal. A
//! light on the mirror of that view direction puts the half vector on the surface
//! normal, so the view-to-half cosine is cos 45 degrees and the material level
//! changes only the Schlick Fresnel term. The light's specular scale isolates the
//! highlight: the centre sample at scale one minus the sample at scale zero.

use super::*;
use worldrunner_render_plan::{SceneBlend, SceneBlendKind};

/// A glossy dielectric: the GGX peak at the mirror direction then dwarfs the diffuse
/// lobe, so the 16-bit capture resolves the highlight to well under a part in a
/// thousand. Geometry is identical across levels, so only Fresnel changes.
fn glossy(alpha: SceneAlphaMode) -> SceneMaterial {
    SceneMaterial::new(SceneMaterialParts {
        albedo: TextureHandle::from_raw(0),
        normal: None,
        roughness_metallic: None,
        ambient_occlusion: None,
        self_illumination: None,
        roughness_micro: 200_000,
        metalness_micro: 0,
        alpha_mode: alpha,
        double_sided: false,
    })
    .expect("the fixture material carries in-range scalars")
}

const MODES: [SceneAlphaMode; 2] = [
    SceneAlphaMode::Opaque,
    SceneAlphaMode::Blend(SceneBlend::new(SceneBlendKind::Straight)),
];

fn mirror_lamp(specular_scale_micro: u32) -> SceneLocalLightParts {
    SceneLocalLightParts {
        position_millimeters: [0, 1414, 1414],
        range_millimeters: 4000,
        intensity_micro: 1_000_000,
        decay_micro: 2_000_000,
        specular_scale_micro,
        ..local([1_000_000, 1_000_000, 1_000_000])
    }
}

fn centre(material: &SceneMaterial, specular_scale_micro: u32) -> [f32; 4] {
    let context = context();
    let scene = dark_scene_with(
        material,
        quad(),
        vec![placement(SceneTransform::IDENTITY)],
        light_set([mirror_lamp(specular_scale_micro)]),
    );
    let image = super::linear_hdr::linear_capture(&context, &scene);
    super::linear_hdr::center(&image)
}

fn highlight(material: &SceneMaterial) -> f64 {
    f64::from(centre(material, 4_000_000)[0] - centre(material, 0)[0])
}

/// Schlick's Fresnel at the fixture's view-to-half cosine for Godot's dielectric
/// reflectance `0.16 * specular^2`.
fn schlick(specular: f64) -> f64 {
    let f0 = 0.16 * specular * specular;
    f0 + (1.0 - f0) * (1.0 - std::f64::consts::FRAC_1_SQRT_2).powi(5)
}

#[test]
fn default_specular_renders_bit_identical_to_an_explicit_half() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for alpha in MODES {
        let stock = material(alpha, false);
        let explicit = stock
            .with_specular_micro(SceneMaterial::DEFAULT_SPECULAR_MICRO)
            .unwrap();
        assert_eq!(
            centre(&stock, 1_000_000).map(f32::to_bits),
            centre(&explicit, 1_000_000).map(f32::to_bits),
            "{alpha:?}"
        );
    }
}

#[test]
fn the_highlight_scales_with_godots_dielectric_reflectance() {
    let _session = crate::test_support::SceneTestSession::acquire();
    for alpha in MODES {
        let stock = glossy(alpha);
        let reference = highlight(&stock);
        let diffuse = f64::from(centre(&stock, 0)[0]);
        assert!(
            reference > 20.0 * diffuse,
            "{alpha:?}: stock highlight {reference} must dwarf the diffuse {diffuse}"
        );
        for (micro, specular) in [(320_000, 0.32), (200_000, 0.2), (0, 0.0), (1_000_000, 1.0)] {
            let level = stock.with_specular_micro(micro).unwrap();
            let ratio = highlight(&level) / reference;
            let want = schlick(specular) / schlick(0.5);
            assert!(
                (ratio - want).abs() <= want * 0.005,
                "{alpha:?} specular {specular}: ratio {ratio} vs Schlick {want}"
            );
        }
    }
}

#[test]
fn the_level_moves_only_the_highlight_not_the_diffuse() {
    let _session = crate::test_support::SceneTestSession::acquire();
    // With the light's specular scale at zero the material level can change only
    // the diffuse weight (1 - F), which at cos 45 degrees and these reflectances
    // stays within a few percent: the visible change is the highlight.
    for alpha in MODES {
        let stock = material(alpha, false);
        let low = stock.with_specular_micro(320_000).unwrap();
        let [stock_red, ..] = centre(&stock, 0);
        let [low_red, ..] = centre(&low, 0);
        assert!(stock_red > 0.0, "{alpha:?}");
        let want = (1.0 - schlick(0.32)) / (1.0 - schlick(0.5));
        let ratio = f64::from(low_red) / f64::from(stock_red);
        assert!(
            (ratio - want).abs() <= want * 0.005,
            "{alpha:?}: diffuse ratio {ratio} vs {want}"
        );
    }
}
