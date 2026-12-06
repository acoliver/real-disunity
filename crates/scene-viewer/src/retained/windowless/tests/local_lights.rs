use super::*;
use worldrunner_render_plan::{
    SceneAmbient, SceneColor, SceneEffects, SceneEffectsParts, SceneLocalLight,
    SceneLocalLightKind, SceneLocalLightParts, SceneLocalLights, SceneSky, SceneSun, SceneTint,
};

fn lamps(rgb: [u32; 3]) -> SceneLocalLights {
    SceneLocalLights::new(vec![
        SceneLocalLight::new(SceneLocalLightParts {
            kind: SceneLocalLightKind::Point,
            position_millimeters: [0, 0, 600],
            color: SceneTint::new(rgb).unwrap(),
            intensity_micro: 4_000_000,
            range_millimeters: 2000,
            decay_micro: 1_000_000,
            specular_scale_micro: 1_000_000,
            layer_mask: u32::MAX,
        })
        .unwrap(),
    ])
    .unwrap()
}

fn dark_source() -> RenderScene {
    let scene = crate::renderer::retained_tests::source();
    let base = scene.effects().unwrap();
    let black = SceneColor {
        red: 0,
        green: 0,
        blue: 0,
    };
    let effects = SceneEffects::new(SceneEffectsParts {
        sky: SceneSky::ProceduralHemisphere {
            zenith: black,
            horizon: black,
        },
        sun: SceneSun {
            irradiance_micro: 0,
            ..*base.sun()
        },
        ambient: SceneAmbient {
            sky_irradiance_micro: 0,
            ground_irradiance_micro: 0,
        },
        shadows: base.shadows().clone(),
        grading: *base.grading(),
        camera: *base.camera(),
        ssao: None,
        water: None,
        anti_alias: worldrunner_render_plan::SceneAntiAlias::Disabled,
        post: vec![],
    })
    .unwrap();
    scene
        .with_objects_and_effects(scene.geometry().objects().to_vec(), Some(effects))
        .unwrap()
}

#[test]
fn retained_local_lights_recolor_the_next_capture() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let source = dark_source()
        .with_local_lights(lamps([1_000_000, 0, 0]))
        .unwrap();
    let host = host(source);
    let mut run = host.windowless(&mut driver, None).unwrap();
    let first = capture(&mut run, &events).1;
    run.host_mut()
        .apply(RetainedUpdate::LocalLights(lamps([0, 1_000_000, 0])))
        .unwrap();
    let next = capture(&mut run, &events).1;
    let center = |image: &RgbaImage| image.pixels.as_chunks::<4>().0[32 * 64 + 32];
    let [r, g, b, _] = center(&first);
    assert!(r > 120 && g < 5 && b < 5, "{r}, {g}, {b}");
    let [r, g, b, _] = center(&next);
    assert!(r < 5 && g > 120 && b < 5, "{r}, {g}, {b}");
    run.shutdown().unwrap();
}
