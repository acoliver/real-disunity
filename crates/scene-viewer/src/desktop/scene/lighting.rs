use crate::desktop::scene::{Environment, PointLight};
use worldrunner_render_plan::{
    SceneAmbient, SceneCamera, SceneColor, SceneColorGrading, SceneDirection, SceneEffects,
    SceneEffectsParts, SceneLocalLight, SceneLocalLightKind, SceneLocalLightParts,
    SceneLocalLights, SceneShadowCascades, SceneSky, SceneSsao, SceneSsaoDepthFootprint,
    SceneSsaoFilter, SceneSsaoKernel, SceneSsaoReceiver, SceneSun, SceneTint,
};

pub(super) fn effects(
    environment: Environment,
    camera: SceneCamera,
    has_lights: bool,
) -> Result<Option<SceneEffects>, String> {
    if environment == Environment::default() && !has_lights {
        return Ok(None);
    }
    let direction = if environment.sun == [0; 3] && environment.irradiance == 0 {
        [0, 0, 1_000_000]
    } else {
        environment.sun
    };
    let sun = SceneSun {
        direction: SceneDirection::new(direction).map_err(|error| error.to_string())?,
        irradiance_micro: u64::from(environment.irradiance),
    };
    let effects = SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: SceneSky::ProceduralHemisphere {
            zenith: color(environment.zenith)?,
            horizon: color(environment.horizon)?,
        },
        sun,
        ambient: SceneAmbient {
            sky_irradiance_micro: u64::from(environment.sky),
            ground_irradiance_micro: u64::from(environment.ground),
        },
        shadows: SceneShadowCascades::new(vec![u64::from(environment.shadow_extent.max(1))], 0)
            .map_err(|error| error.to_string())?,
        ssao: ssao(environment)?,
        camera,
        grading: SceneColorGrading {
            exposure_micro: 1_000_000,
            contrast_micro: 1_000_000,
            saturation_micro: 1_000_000,
        },
        post: Vec::new(),
        anti_alias: worldrunner_render_plan::SceneAntiAlias::Disabled,
    })
    .map_err(|error| error.to_string())?;
    Ok(Some(effects))
}

pub(super) fn local_lights(sources: &[PointLight]) -> Result<SceneLocalLights, String> {
    let lights = sources
        .iter()
        .map(|light| {
            let color = SceneTint::new(light.tint).map_err(|error| error.to_string())?;
            SceneLocalLight::new(SceneLocalLightParts {
                kind: SceneLocalLightKind::Point,
                position_millimeters: light.pos.map(i64::from),
                color,
                intensity_micro: light.intensity,
                range_millimeters: light.range,
                decay_micro: 2_000_000,
                specular_scale_micro: light.specular,
                layer_mask: u32::MAX,
            })
            .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, String>>()?;
    SceneLocalLights::new(lights).map_err(|error| error.to_string())
}

fn ssao(environment: Environment) -> Result<Option<SceneSsao>, String> {
    if environment.occlusion == 0 {
        return Ok(None);
    }
    let settings = SceneSsao {
        receiver: SceneSsaoReceiver::Nearest,
        depth_footprint: SceneSsaoDepthFootprint::default(),
        kernel: SceneSsaoKernel::Hemisphere,
        filter: SceneSsaoFilter::DepthAwareBox,
        sample_count: 16,
        bias_millimeters: 18,
        radius_millimeters: u64::from(environment.radius),
        intensity_micro: u64::from(environment.occlusion),
        horizon_angle_millidegrees: 115_000,
    };
    settings.validate().map_err(|error| error.to_string())?;
    Ok(Some(settings))
}

fn color(rgb: u32) -> Result<SceneColor, String> {
    if rgb > 0x00ff_ffff {
        return Err(format!("environment color {rgb:#x} exceeds 0xRRGGBB"));
    }
    Ok(SceneColor {
        red: ((rgb >> 16) & 255) as u8,
        green: ((rgb >> 8) & 255) as u8,
        blue: (rgb & 255) as u8,
    })
}
