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

/// Frames and polls until `count` reports arrive, or `None` when the adapter cannot measure.
fn take_reports(
    run: &mut WindowlessRetained<'_>,
    count: usize,
) -> Option<Vec<crate::LocalLightDiagnostics>> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut reports = Vec::new();
    while reports.len() < count {
        assert!(Instant::now() < deadline, "only {} reports", reports.len());
        run.frame().unwrap();
        run.poll().unwrap();
        for frame in run.host_mut().take_local_light_diagnostics() {
            match frame {
                crate::FrameLightDiagnostics::Complete(report) => reports.push(*report),
                crate::FrameLightDiagnostics::Unavailable {
                    error: crate::LocalLightDiagnosticsError::Unsupported,
                    ..
                } => {
                    eprintln!("adapter lacks writable fragment storage");
                    return None;
                }
                crate::FrameLightDiagnostics::Unavailable { frame_id, error } => {
                    panic!("frame {frame_id} not measured: {error}")
                }
            }
        }
    }
    Some(reports)
}

fn assert_distinct_ascending(reports: &[crate::LocalLightDiagnostics]) {
    assert!(
        reports
            .windows(2)
            .all(|pair| pair[0].frame_id < pair[1].frame_id),
        "{:?}",
        reports
            .iter()
            .map(|report| report.frame_id)
            .collect::<Vec<_>>()
    );
}

#[test]
fn requested_frames_report_local_light_work_under_their_frame_ids() {
    let mut driver = Driver::default();
    let source = dark_source()
        .with_local_lights(lamps([1_000_000, 0, 0]))
        .unwrap();
    let mut run = host(source).windowless(&mut driver, None).unwrap();
    run.frame().unwrap();
    run.poll().unwrap();
    assert!(run.host_mut().take_local_light_diagnostics().is_empty());
    run.host_mut().request_local_light_diagnostics(3);
    let Some(reports) = take_reports(&mut run, 3) else {
        run.shutdown().unwrap();
        return;
    };
    assert_distinct_ascending(&reports);
    for report in &reports {
        assert_eq!(report.cpu.active_records, 1, "{report:?}");
        let candidates = report.candidates.summary().expect("shaded fragments");
        assert_eq!(candidates.max, 1);
        assert!(report.survivors.summary().expect("shaded fragments").max <= 1);
        assert!(!report.candidates.saturated && !report.survivors.saturated);
    }
    for _ in 0..4 {
        run.frame().unwrap();
        run.poll().unwrap();
    }
    assert!(run.host_mut().take_local_light_diagnostics().is_empty());
    run.shutdown().unwrap();
}

#[test]
fn measured_frames_draw_the_same_pixels_as_unmeasured_frames() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let source = dark_source()
        .with_local_lights(lamps([1_000_000, 0, 0]))
        .unwrap();
    let mut run = host(source).windowless(&mut driver, None).unwrap();
    let stock = capture(&mut run, &events).1;
    assert!(run.host_mut().take_local_light_diagnostics().is_empty());
    run.host_mut().request_local_light_diagnostics(u32::MAX);
    let measured = capture(&mut run, &events).1;
    run.host_mut().request_local_light_diagnostics(0);
    assert_eq!(stock.pixels, measured.pixels);
    run.shutdown().unwrap();
}

#[test]
fn a_resize_and_light_replacement_mid_request_keep_each_report_once() {
    // A request is spent when its frame is encoded; its report arrives frames later. So count
    // every report against the whole request, not per phase.
    const REQUESTED: u32 = 10;
    let mut driver = Driver::default();
    let source = dark_source()
        .with_local_lights(lamps([1_000_000, 0, 0]))
        .unwrap();
    let mut run = host(source).windowless(&mut driver, None).unwrap();
    run.host_mut().request_local_light_diagnostics(REQUESTED);
    let Some(mut reports) = take_reports(&mut run, 1) else {
        run.shutdown().unwrap();
        return;
    };
    run.resize([48, 40]).unwrap();
    reports.extend(take_reports(&mut run, 1).unwrap());
    run.host_mut()
        .apply(RetainedUpdate::LocalLights(
            SceneLocalLights::new(vec![]).unwrap(),
        ))
        .unwrap();
    let remaining = usize::try_from(REQUESTED)
        .unwrap()
        .checked_sub(reports.len())
        .expect("no excess reports");
    assert!(remaining >= 2, "the request ran out before the replacement");
    reports.extend(take_reports(&mut run, remaining).unwrap());
    assert_eq!(reports.len(), usize::try_from(REQUESTED).unwrap());
    assert_distinct_ascending(&reports);
    assert_eq!(reports[0].cpu.active_records, 1);
    let last = reports.last().unwrap();
    assert_eq!(last.cpu.active_records, 0, "{last:?}");
    assert!(last.candidates.summary().is_none_or(|s| s.max == 0));
    for _ in 0..4 {
        run.frame().unwrap();
        run.poll().unwrap();
    }
    assert!(run.host_mut().take_local_light_diagnostics().is_empty());
    run.shutdown().unwrap();
}
