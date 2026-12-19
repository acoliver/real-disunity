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

fn light_host(source: RenderScene, gpu_timing: bool, shadowed: bool) -> RetainedHost {
    RetainedHost::new(
        source,
        crate::ViewerOptions {
            size: [64, 64],
            render_clock: RenderClock::Fixed(Duration::ZERO),
            game: crate::GameRendering::default(),
            gpu_timing,
            shadows: shadowed.then(crate::renderer::retained_tests::shadow_settings),
            ..crate::tests::options()
        },
    )
    .unwrap()
}

fn lit_source() -> RenderScene {
    dark_source()
        .with_local_lights(lamps([1_000_000, 0, 0]))
        .unwrap()
}

/// Frames and polls until at least `count` outcomes arrive; one poll can deliver several. Every
/// outcome must be measured: the test adapter supports the capture, so `Unavailable` or
/// `Unmeasured` is a failure.
fn take_reports(
    run: &mut WindowlessRetained<'_>,
    count: usize,
) -> Vec<crate::LocalLightDiagnostics> {
    let mut reports = Vec::new();
    for outcome in take_outcomes(run, count) {
        match outcome {
            crate::FrameLightDiagnostics::Complete(report) => reports.push(*report),
            other => panic!("frame not measured: {other:?}"),
        }
    }
    reports
}

fn take_outcomes(
    run: &mut WindowlessRetained<'_>,
    count: usize,
) -> Vec<crate::FrameLightDiagnostics> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut outcomes = Vec::new();
    while outcomes.len() < count {
        assert!(
            Instant::now() < deadline,
            "only {} outcomes",
            outcomes.len()
        );
        run.frame_settled().unwrap();
        run.poll().unwrap();
        outcomes.extend(run.host_mut().take_local_light_diagnostics());
    }
    outcomes
}

fn presented(events: &RefCell<Vec<RetainedEvent>>) -> Vec<u64> {
    events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            RetainedEvent::Presented { frame } => Some(*frame),
            _ => None,
        })
        .collect()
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

fn assert_nothing_more(run: &mut WindowlessRetained<'_>) {
    for _ in 0..4 {
        run.frame_settled().unwrap();
        run.poll().unwrap();
    }
    assert!(run.host_mut().take_local_light_diagnostics().is_empty());
}

fn assert_one_light_measured(report: &crate::LocalLightDiagnostics) {
    assert_eq!(report.cpu.active_records, 1, "{report:?}");
    assert_eq!(
        report.candidates.summary().expect("shaded fragments").max,
        1
    );
    assert_eq!(report.survivors.summary().expect("shaded fragments").max, 1);
    assert!(!report.candidates.saturated && !report.survivors.saturated);
}

#[test]
fn requested_frames_report_under_their_presented_and_timing_frame_ids() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = light_host(lit_source(), true, false)
        .windowless(&mut driver, None)
        .unwrap();
    run.frame_settled().unwrap();
    run.poll().unwrap();
    assert!(run.host_mut().take_local_light_diagnostics().is_empty());
    run.host_mut().request_local_light_diagnostics(3);
    assert_eq!(run.host().pending_local_light_diagnostics(), 3);
    let reports = take_reports(&mut run, 3);
    assert_eq!(reports.len(), 3);
    assert_eq!(run.host().pending_local_light_diagnostics(), 0);
    assert_distinct_ascending(&reports);
    reports.iter().for_each(assert_one_light_measured);
    assert_nothing_more(&mut run);
    let frames = presented(&events);
    for report in &reports {
        assert!(
            frames.contains(&report.frame_id),
            "{} not in {frames:?}",
            report.frame_id
        );
    }
    // Pair with timings whenever the adapter offers timestamps, decided independently of the host.
    let (supported, _) =
        run.with_renderer(|renderer| crate::renderer::timing::adapter_timing(renderer));
    if supported.is_empty() {
        eprintln!("selected adapter lacks timestamps; pairing with Presented only");
    } else {
        assert_eq!(run.host().gpu_timing(), crate::GpuTiming::Enabled);
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut timed = Vec::new();
        while !reports
            .iter()
            .all(|report| timed.contains(&report.frame_id))
        {
            assert!(Instant::now() < deadline, "timed frames {timed:?}");
            timed.extend(
                run.host_mut()
                    .take_gpu_timings()
                    .iter()
                    .map(crate::FrameGpuTiming::frame_id),
            );
            run.frame_settled().unwrap();
            run.poll().unwrap();
        }
    }
    run.shutdown().unwrap();
}

#[test]
fn a_shadowed_scene_is_measured() {
    let mut driver = Driver::default();
    let mut run = light_host(lit_source(), false, true)
        .windowless(&mut driver, None)
        .unwrap();
    run.host_mut().request_local_light_diagnostics(2);
    let reports = take_reports(&mut run, 2);
    assert_eq!(reports.len(), 2);
    assert_distinct_ascending(&reports);
    reports.iter().for_each(assert_one_light_measured);
    assert_nothing_more(&mut run);
    run.shutdown().unwrap();
}

#[test]
fn a_depth_fitted_scene_spends_each_request_as_unmeasured() {
    let source = lit_source();
    let effects = super::timing::depth_fitted(source.effects().unwrap().clone());
    let source = source
        .with_objects_and_effects(source.geometry().objects().to_vec(), Some(effects))
        .unwrap();
    let mut driver = Driver::default();
    let mut run = light_host(source, false, true)
        .windowless(&mut driver, None)
        .unwrap();
    run.host_mut().request_local_light_diagnostics(2);
    let outcomes = take_outcomes(&mut run, 2);
    assert_eq!(outcomes.len(), 2);
    for outcome in &outcomes {
        assert!(
            matches!(
                outcome,
                crate::FrameLightDiagnostics::Unmeasured {
                    reason: crate::UnmeasuredFrame::DepthFitted,
                    ..
                }
            ),
            "{outcome:?}"
        );
    }
    assert!(outcomes[0].frame_id() < outcomes[1].frame_id());
    assert_eq!(run.host().pending_local_light_diagnostics(), 0);
    assert_nothing_more(&mut run);
    run.shutdown().unwrap();
}

#[test]
fn measured_frames_draw_the_same_pixels_as_unmeasured_frames() {
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = light_host(lit_source(), false, false)
        .windowless(&mut driver, None)
        .unwrap();
    let stock = capture(&mut run, &events).1;
    assert!(run.host_mut().take_local_light_diagnostics().is_empty());
    let before = presented(&events).len();
    run.host_mut().request_local_light_diagnostics(u32::MAX);
    let measured = capture(&mut run, &events).1;
    run.host_mut().request_local_light_diagnostics(0);
    let measured_frames = presented(&events)[before..].to_vec();
    assert!(!measured_frames.is_empty());
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut reports = Vec::new();
    while reports.len() < measured_frames.len() {
        assert!(
            Instant::now() < deadline,
            "{} of {} reports",
            reports.len(),
            measured_frames.len()
        );
        run.poll().unwrap();
        run.frame_settled().unwrap();
        for outcome in run.host_mut().take_local_light_diagnostics() {
            match outcome {
                crate::FrameLightDiagnostics::Complete(report) => reports.push(report.frame_id),
                other => panic!("frame not measured: {other:?}"),
            }
        }
    }
    for frame in &measured_frames {
        assert!(
            reports.contains(frame),
            "captured frame {frame} has no report: {reports:?}"
        );
    }
    assert_eq!(stock.pixels, measured.pixels);
    run.shutdown().unwrap();
}

#[test]
fn a_resize_and_light_replacement_mid_request_keep_each_report_once() {
    // A request is spent when its frame is encoded; its report arrives frames later, so later
    // phases are checked against the frame ids presented after each change.
    const REQUESTED: u32 = 10;
    let mut driver = Driver::default();
    let events = driver.events.clone();
    let mut run = light_host(lit_source(), false, false)
        .windowless(&mut driver, None)
        .unwrap();
    run.host_mut().request_local_light_diagnostics(REQUESTED);
    let mut reports = take_reports(&mut run, 1);
    let resized_after = presented(&events).last().copied().unwrap();
    run.resize([48, 40]).unwrap();
    reports.extend(take_reports(&mut run, 1));
    let replaced_after = presented(&events).last().copied().unwrap();
    run.host_mut()
        .apply(RetainedUpdate::LocalLights(
            SceneLocalLights::new(vec![]).unwrap(),
        ))
        .unwrap();
    let pending = run.host().pending_local_light_diagnostics();
    assert!(pending > 0, "the request ran out before the replacement");
    let total = usize::try_from(REQUESTED).unwrap();
    let remaining = total.checked_sub(reports.len()).expect("no excess reports");
    reports.extend(take_reports(&mut run, remaining));
    assert_eq!(reports.len(), total);
    assert_distinct_ascending(&reports);
    assert!(reports.iter().any(|report| report.frame_id > resized_after));
    assert_one_light_measured(&reports[0]);
    let after: Vec<_> = reports
        .iter()
        .filter(|report| report.frame_id > replaced_after + 1)
        .collect();
    assert!(!after.is_empty(), "no frame measured after the replacement");
    for report in after {
        assert_eq!(report.cpu.active_records, 0, "{report:?}");
        assert_eq!(
            report.candidates.summary().expect("shaded fragments").max,
            0
        );
    }
    assert_nothing_more(&mut run);
    run.shutdown().unwrap();
}
