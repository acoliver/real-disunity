//! Behavioural claims about the per-frame uniform block.

use super::{FRAME_UNIFORM_BYTES, FrameError, FrameUniform};
use crate::view::{CameraPose, SceneView, Viewport};
use glam::Vec3;
use worldrunner_render_plan::SceneDirection;
use worldrunner_render_plan::{
    SceneAmbient, SceneAntiAlias, SceneCamera, SceneColor, SceneColorGrading, SceneEffects,
    SceneEffectsParts, SceneShadowCascades, SceneSky, SceneSun,
};

/// Reads one little-endian `f32` back out of the encoded block.
fn read_f32(bytes: &[u8; FRAME_UNIFORM_BYTES], offset: usize) -> f32 {
    let mut word = [0u8; 4];
    word.copy_from_slice(&bytes[offset..offset + 4]);
    f32::from_le_bytes(word)
}

/// A direction pointing due east, expressed the way the domain stores it.
fn east() -> SceneDirection {
    SceneDirection::new([1_000_000, 0, 0]).unwrap()
}

fn effects(sky: SceneSky, sun: SceneSun, ambient: SceneAmbient) -> SceneEffects {
    SceneEffects::new(SceneEffectsParts {
        water: None,
        sky,
        sun,
        ambient,
        shadows: SceneShadowCascades::new(vec![10_000, 40_000], 50_000)
            .expect("two ascending cascades are valid"),
        ssao: None,
        camera: SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 1_000_000,
        },
        grading: SceneColorGrading {
            exposure_micro: 1_000_000,
            contrast_micro: 1_000_000,
            saturation_micro: 1_000_000,
        },
        post: Vec::new(),
        anti_alias: SceneAntiAlias::Disabled,
    })
    .expect("the fixture effects are valid")
}

fn procedural(zenith: SceneColor, horizon: SceneColor) -> SceneSky {
    SceneSky::ProceduralHemisphere { zenith, horizon }
}

fn grey(level: u8) -> SceneColor {
    SceneColor {
        red: level,
        green: level,
        blue: level,
    }
}

fn view() -> SceneView {
    SceneView::new(
        CameraPose {
            eye_millimeters: [1_000, 2_000, 3_000],
            target_millimeters: [1_000, 12_000, 3_000],
        },
        SceneCamera {
            vertical_fov_millidegrees: 60_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 1_000_000,
        },
        Viewport {
            width: 1_920,
            height: 1_080,
        },
    )
    .expect("the fixture pose is well formed")
}

fn uniform(sky: SceneSky, sun: SceneSun, ambient: SceneAmbient) -> FrameUniform {
    FrameUniform::new(&view(), Some(&effects(sky, sun, ambient))).expect("the fixture frame builds")
}

fn lit() -> FrameUniform {
    uniform(
        procedural(grey(255), grey(255)),
        SceneSun {
            direction: east(),
            irradiance_micro: 1_000_000,
        },
        SceneAmbient {
            sky_irradiance_micro: 1_000_000,
            ground_irradiance_micro: 1_000_000,
        },
    )
}

#[test]
fn exposure_reaches_the_shader_in_its_own_lane() {
    // The grading block has always been decoded and has never reached a
    // shader, which is why the frame rendered about 2.2 stops under the
    // reference. The failure mode was silence: a correct value sitting in a
    // struct nothing read. Asserting the byte lands at the offset the shader
    // reads is what makes the plumbing observable rather than assumed.
    let bytes = lit().to_bytes();
    assert!(
        (read_f32(&bytes, 144) - 1.0).abs() < f32::EPSILON,
        "the default grading exposure of 1.0 must occupy the first grading lane"
    );
}

#[test]
fn the_sun_direction_stays_in_scene_space() {
    // The shader shades in Z-up, which is why its hemisphere term reads
    // normal.z. A sun converted to Y-up here would light the world from a
    // quarter-turn away while leaving geometry correctly placed.
    let frame = lit();
    assert!(
        (frame.sun_direction - Vec3::X).length() < 1.0e-6,
        "an eastward sun must stay eastward, got {:?}",
        frame.sun_direction
    );
    let bytes = frame.to_bytes();
    assert!((read_f32(&bytes, 80) - 1.0).abs() < 1.0e-6);
    assert!(read_f32(&bytes, 84).abs() < 1.0e-6);
    assert!(read_f32(&bytes, 88).abs() < 1.0e-6);
}

#[test]
fn invalid_sun_directions_fail_at_the_contract() {
    for components in [[0; 3], [0, 0, 500_000]] {
        assert_eq!(
            SceneDirection::new(components),
            Err(worldrunner_render_plan::SceneValidationError::DirectionNotNormalized)
        );
    }
}

#[test]
fn sky_colour_is_decoded_with_the_piecewise_srgb_curve() {
    // A 2.2-power approximation differs by several percent at low levels,
    // which is exactly where ambient is the only light and the error shows.
    let frame = uniform(
        procedural(grey(10), grey(10)),
        SceneSun {
            direction: east(),
            irradiance_micro: 0,
        },
        SceneAmbient {
            sky_irradiance_micro: 1_000_000,
            ground_irradiance_micro: 1_000_000,
        },
    );
    let expected = (10.0 / 255.0) / 12.92;
    assert!(
        (frame.ambient_sky.x - expected).abs() < 1.0e-6,
        "the linear segment must be used below the threshold, got {}",
        frame.ambient_sky.x
    );
    let approximation = (10.0f32 / 255.0).powf(2.2);
    assert!(
        (frame.ambient_sky.x - approximation).abs() > 1.0e-4,
        "the piecewise curve must be distinguishable from a 2.2 power"
    );
}

#[test]
fn the_zenith_lights_the_upper_hemisphere_and_the_horizon_the_lower() {
    // Light arriving from below has bounced off the ground, and the horizon
    // colour is the closest thing the procedural sky records to it. Swapping
    // the two inverts the vertical shading gradient across the whole world.
    let frame = uniform(
        procedural(grey(255), grey(0)),
        SceneSun {
            direction: east(),
            irradiance_micro: 0,
        },
        SceneAmbient {
            sky_irradiance_micro: 1_000_000,
            ground_irradiance_micro: 1_000_000,
        },
    );
    assert!(frame.ambient_sky.x > 0.9, "the zenith drives the sky term");
    assert!(
        frame.ambient_ground.x < 1.0e-6,
        "the horizon drives the ground term"
    );
}

#[test]
fn a_dome_sky_cannot_supply_hemispheric_ambient() {
    // Deriving ambient from a dome would mean prefiltering it, which this
    // renderer does not do. Substituting a neutral grey would be a silent
    // invention with no basis in the authored data.
    let error = FrameUniform::new(
        &view(),
        Some(&effects(
            SceneSky::DomeTexture {
                texture: worldrunner_render_plan::TextureHandle::from_raw(0),
            },
            SceneSun {
                direction: east(),
                irradiance_micro: 1_000_000,
            },
            SceneAmbient {
                sky_irradiance_micro: 1_000_000,
                ground_irradiance_micro: 1_000_000,
            },
        )),
    )
    .expect_err("a dome sky is reported");
    assert_eq!(error, FrameError::AmbientFromDomeTexture);
}

#[test]
fn dome_sky_with_explicitly_zero_ambient_builds_a_frame() {
    let dome = effects(
        SceneSky::DomeTexture {
            texture: worldrunner_render_plan::TextureHandle::from_raw(0),
        },
        SceneSun {
            direction: east(),
            irradiance_micro: 0,
        },
        SceneAmbient {
            sky_irradiance_micro: 0,
            ground_irradiance_micro: 0,
        },
    );
    let frame = FrameUniform::new(&view(), Some(&dome)).unwrap();
    assert_eq!(frame.ambient_sky, Vec3::ZERO);
    assert_eq!(frame.ambient_ground, Vec3::ZERO);
}
fn water_effects() -> SceneEffects {
    let base = effects(
        procedural(grey(255), grey(255)),
        SceneSun {
            direction: east(),
            irradiance_micro: 1_000_000,
        },
        SceneAmbient {
            sky_irradiance_micro: 1_000_000,
            ground_irradiance_micro: 1_000_000,
        },
    );
    SceneEffects::new(SceneEffectsParts {
        water: Some(worldrunner_render_plan::SceneWaterBody {
            material: worldrunner_render_plan::SceneWaterSettings::STOCK,
            surface: worldrunner_render_plan::SceneWaterSurface::Rectangle,
            flow_millimeters_per_second: [0; 2],
            height_millimeters: 0,
            color_micro: [500_000; 3],
            absorption_micro: [1_000_000; 3],
            roughness_micro: 500_000,
            east_min_millimeters: 0,
            north_min_millimeters: 0,
            east_extent_millimeters: 1000,
            north_extent_millimeters: 1000,
        }),
        sky: *base.sky(),
        sun: *base.sun(),
        ambient: *base.ambient(),
        shadows: base.shadows().clone(),
        ssao: None,
        camera: *base.camera(),
        grading: *base.grading(),
        post: Vec::new(),
        anti_alias: *base.anti_alias(),
    })
    .unwrap()
}

#[test]
fn stock_water_is_admitted_without_an_authored_refraction_bound() {
    let effects = water_effects();
    assert!(FrameUniform::new(&view(), Some(&effects)).is_ok());
    let explicit_stock = effects
        .with_water_settings(worldrunner_render_plan::SceneWaterSettings::STOCK)
        .unwrap();
    assert!(FrameUniform::new(&view(), Some(&explicit_stock)).is_ok());
}

#[test]
fn authored_refraction_bounds_are_admitted_before_upload() {
    for bound in [0, 125] {
        let effects = water_effects()
            .with_water_settings(worldrunner_render_plan::SceneWaterSettings {
                refraction_millimeters: Some(bound),
                ..worldrunner_render_plan::SceneWaterSettings::STOCK
            })
            .unwrap();
        assert!(FrameUniform::new(&view(), Some(&effects)).is_ok());
    }
}

#[test]
fn explicit_sh9_does_not_derive_ambient_from_a_dome_texture() {
    use worldrunner_render_plan::{SceneDiffuseEnvironment, SceneSh9};
    let mut coefficients = [[0; 3]; 9];
    coefficients[0] = [250_000; 3];
    let diffuse = SceneDiffuseEnvironment::Sh9(SceneSh9::new(coefficients).unwrap());
    let authored = effects(
        SceneSky::DomeTexture {
            texture: worldrunner_render_plan::TextureHandle::from_raw(0),
        },
        SceneSun {
            direction: east(),
            irradiance_micro: 0,
        },
        SceneAmbient {
            sky_irradiance_micro: 1_000_000,
            ground_irradiance_micro: 1_000_000,
        },
    )
    .with_diffuse_environment(diffuse);
    let frame = FrameUniform::new(&view(), Some(&authored)).unwrap();
    assert_eq!(frame.diffuse_environment, diffuse);
    assert_eq!(frame.ambient_sky, Vec3::ZERO);
    assert_eq!(frame.ambient_ground, Vec3::ZERO);
    assert_eq!(
        read_f32(&frame.to_bytes(), 160).to_bits(),
        0.25_f32.to_bits()
    );
}
