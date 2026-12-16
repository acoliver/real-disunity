use worldrunner::scene::plan::SceneCamera;
use worldrunner::scene::plan::{
    SceneAmbient, SceneAntiAlias, SceneColor, SceneColorGrading, SceneDirection, SceneEffects,
    SceneEffectsParts, SceneLocalLight, SceneLocalLightKind, SceneLocalLightParts,
    SceneLocalLights, SceneShadowCascades, SceneSky, SceneSsao, SceneSsaoDepthFootprint,
    SceneSsaoFilter, SceneSsaoKernel, SceneSsaoReceiver, SceneSun, SceneTint,
};

pub(super) fn effects(camera: SceneCamera) -> Result<SceneEffects, String> {
    SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: SceneSky::ProceduralHemisphere {
            zenith: SceneColor {
                red: 151,
                green: 180,
                blue: 210,
            },
            horizon: SceneColor {
                red: 88,
                green: 103,
                blue: 120,
            },
        },
        sun: SceneSun {
            direction: SceneDirection::new([0, -600_000, 800_000])
                .map_err(|error| error.to_string())?,
            irradiance_micro: 2_100_000,
        },
        ambient: SceneAmbient {
            sky_irradiance_micro: 620_000,
            ground_irradiance_micro: 500_000,
        },
        shadows: SceneShadowCascades::new(vec![14_000, 30_000, 60_000], 120_000)
            .map_err(|error| error.to_string())?,
        ssao: Some(SceneSsao {
            receiver: SceneSsaoReceiver::Nearest,
            depth_footprint: SceneSsaoDepthFootprint::default(),
            kernel: SceneSsaoKernel::Hemisphere,
            filter: SceneSsaoFilter::DepthAwareBox,
            sample_count: 16,
            bias_millimeters: 18,
            radius_millimeters: 650,
            intensity_micro: 500_000,
            horizon_angle_millidegrees: 115_000,
        }),
        camera,
        grading: SceneColorGrading {
            exposure_micro: 1_000_000,
            contrast_micro: 1_000_000,
            saturation_micro: 1_000_000,
        },
        post: Vec::new(),
        anti_alias: SceneAntiAlias::Disabled,
    })
    .map_err(|error| error.to_string())
}

pub(super) fn local_lights() -> Result<SceneLocalLights, String> {
    let warmth =
        SceneTint::new([1_000_000, 760_000, 510_000]).map_err(|error| error.to_string())?;
    let gold_fill =
        SceneTint::new([1_000_000, 880_000, 680_000]).map_err(|error| error.to_string())?;
    let lights = [
        ([-5_500, -3_000, 6_500], warmth, 16_000_000, 20_000),
        ([6_000, 3_000, 5_500], gold_fill, 9_000_000, 18_000),
    ]
    .into_iter()
    .map(|(position, color, intensity, range)| {
        SceneLocalLight::new(SceneLocalLightParts {
            kind: SceneLocalLightKind::Point,
            position_millimeters: position,
            color,
            intensity_micro: intensity,
            range_millimeters: range,
            decay_micro: 2_000_000,
            specular_scale_micro: 450_000,
            layer_mask: u32::MAX,
        })
        .map_err(|error| error.to_string())
    })
    .collect::<Result<Vec<_>, _>>()?;
    SceneLocalLights::new(lights).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn general_scene_lighting_has_fill_and_contact_occlusion() {
        let camera = SceneCamera {
            vertical_fov_millidegrees: 44_000,
            near_plane_millimeters: 100,
            far_plane_millimeters: 1_000_000,
        };
        let effects = effects(camera).unwrap();

        assert!(effects.sun().irradiance_micro >= 2_000_000);
        assert!(effects.ambient().sky_irradiance_micro >= 600_000);
        assert!(effects.ssao().is_some());
    }
}
