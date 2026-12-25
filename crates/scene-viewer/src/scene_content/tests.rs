use crate::{FrameProfile, ViewerOptions};
use worldrunner_render_plan::{SceneSsr, SceneSsrComposition};

#[test]
fn viewer_options_reach_retained_initial_settings() {
    let settings = SceneSsr {
        max_distance_millimeters: 42_000,
        thickness_slope_micro: 20_000,
        origin_skip_pixels: 4,
        pass_behind_steps: 8,
        roughness_fade_start_micro: Some(200_000),
        luminance_limit_milli: Some(2000),
        composition: SceneSsrComposition::ReplaceEnvironment,
        ..Default::default()
    };
    let options = ViewerOptions {
        ssr: Some(settings),
        frame_profile: FrameProfile::Hdr {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
        },
        ..crate::tests::options()
    };
    let mut host = crate::RetainedHost::new(crate::tests::scene(false), options).unwrap();
    assert_eq!(host.scene().effects().unwrap().ssr(), Some(&settings));
    assert_eq!(
        host.initial_scene().effects().unwrap().ssr(),
        Some(&settings)
    );
    let next = settings_with_distance(settings);
    let effects = host
        .scene()
        .effects()
        .unwrap()
        .clone()
        .with_ssr(next)
        .unwrap();
    host.apply(crate::RetainedUpdate::Settings(Box::new(effects.clone())))
        .unwrap();
    assert_eq!(host.scene().effects().unwrap().ssr(), Some(&next));
    let rebuilds = |host: &crate::RetainedHost| {
        host.preparations_for_test()
            .into_iter()
            .last()
            .unwrap()
            .scene
            .is_some()
    };
    assert!(!rebuilds(&host), "SSR parameters apply without a rebuild");
    let off = effects
        .with_ssr(SceneSsr {
            enabled: false,
            ..next
        })
        .unwrap();
    host.apply(crate::RetainedUpdate::Settings(Box::new(off)))
        .unwrap();
    assert!(rebuilds(&host), "turning reflections off changes pipelines");
}

fn settings_with_distance(settings: SceneSsr) -> SceneSsr {
    SceneSsr {
        max_distance_millimeters: 12_000,
        ..settings
    }
}

#[test]
fn invalid_startup_settings_fail_before_rendering() {
    let mut options = crate::tests::options();
    options.ssr = Some(SceneSsr::default());
    assert!(crate::RetainedHost::new(crate::tests::scene(false), options.clone()).is_ok());
    options.ssr.as_mut().unwrap().max_distance_millimeters = 0;
    assert!(crate::RetainedHost::new(crate::tests::scene(false), options).is_err());
}

#[test]
fn a_zero_presentation_cap_is_an_invalid_option() {
    let mut options = crate::tests::options();
    options.presentation_cap_bytes = Some(0);
    assert!(matches!(
        crate::RetainedHost::new(crate::tests::scene(false), options),
        Err(crate::ViewerError::InvalidOptions(reason)) if reason.contains("presentation cap")
    ));
}
