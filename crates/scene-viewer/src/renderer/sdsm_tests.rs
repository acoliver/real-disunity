use super::retained_tests::{shadow_settings, source};
use super::*;
use worldrunner_render_plan::{SceneDepthAdoption, SceneDepthFitting, SceneDepthSplits};
use worldrunner_render_scene::device::DeviceRequest;
use worldrunner_render_scene::shadows::sdsm::{AdoptedFit, AdoptionPolicy};

fn finish_timed_output(context: &GpuContext, presentation: &Presentation) {
    let output = worldrunner_render_post::color_texture(
        context.device(),
        "depth timing output",
        [64, 64],
        crate::presentation::COLOR,
    );
    let view = output.create_view(&wgpu::TextureViewDescriptor::default());
    let submission = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            presentation.scheduler.encode_output(encoder, &view)
        })
        .unwrap()
        .submit()
        .unwrap();
    context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission.index().unwrap()),
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .unwrap();
}

#[test]
fn depth_fitting_reduction_passes_share_interactive_and_capture_samples() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let instance = worldrunner_render_gpu::test_support::test_instance();
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .unwrap();
    let supported = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
    let context = pollster::block_on(GpuContext::from_adapter(
        adapter,
        &DeviceRequest {
            features: wgpu::Features::empty(),
            timing: worldrunner_render_post::TimingMode::Optional,
            ..DeviceRequest::default()
        },
    ))
    .unwrap();
    assert_eq!(
        context.device().features() & wgpu::Features::TIMESTAMP_QUERY,
        supported
    );
    if supported.is_empty() {
        return;
    }
    let (mut resident, mut presentation) = fixture(&context);
    for (frame_id, capture) in [(0, false), (1, true)] {
        render_frame(
            &context,
            &mut resident,
            &mut presentation,
            (Some(frame_id), capture),
        );
        finish_timed_output(&context, &presentation);
        let samples =
            worldrunner_render_scene::test_support::take_timings(context.device(), 1, || {
                presentation.scheduler.take_timings()
            });
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].frame_id, frame_id);
        for name in ["sdsm receiver initialize", "sdsm receiver reduce", "tone"] {
            assert_eq!(
                samples[0]
                    .passes
                    .iter()
                    .filter(
                        |pass| pass.pass_id == crate::PassId::Stage(crate::StageId::new(name, 0))
                    )
                    .count(),
                1
            );
        }
        assert!(samples[0].passes.iter().any(|pass| pass.pass_id
            == crate::PassId::Geometry(crate::PassEntry::new(crate::PassSlot::Opaque))));
    }
}

/// An HDR frame whose prepass only shadow depth fitting reads times the prepass and its linear
/// depth, and none of the occlusion stages it does not run: the kernel, its filter and the depth
/// hierarchy past level 0 have no reader there.
#[test]
fn hdr_depth_fitting_alone_times_no_occlusion_stages() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let instance = worldrunner_render_gpu::test_support::test_instance();
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .unwrap();
    if !adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
        return;
    }
    let context = pollster::block_on(GpuContext::from_adapter(
        adapter,
        &DeviceRequest {
            features: wgpu::Features::empty(),
            timing: worldrunner_render_post::TimingMode::Optional,
            ..DeviceRequest::default()
        },
    ))
    .unwrap();
    let scene = fitted_scene();
    let effects = scene.effects().unwrap();
    assert!(effects.ssao().is_none() && effects.ssr().is_none());
    let profile = crate::FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    let mut resident = Resident::new(&context, &scene, Some(shadow_settings()), profile).unwrap();
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let mut presentation = crate::presentation::fixtures::presentation_with_profile(
        &context,
        crate::presentation::COLOR,
        size,
        profile,
        scene.effects(),
    )
    .unwrap();
    run_hdr_depth_fitting_timing_frames(&context, &mut resident, &mut presentation);
}

fn run_hdr_depth_fitting_timing_frames(
    context: &GpuContext,
    resident: &mut Resident,
    presentation: &mut Presentation,
) {
    for (frame_id, capture) in [(0, false), (1, true)] {
        render_frame(context, resident, presentation, (Some(frame_id), capture));
        finish_timed_output(context, presentation);
        let samples =
            worldrunner_render_scene::test_support::take_timings(context.device(), 1, || {
                presentation.scheduler.take_timings()
            });
        assert_eq!(samples.len(), 1);
        let passes: Vec<_> = samples[0].passes.iter().map(|pass| pass.pass_id).collect();
        let slots: Vec<_> = passes
            .iter()
            .filter_map(|id| match id {
                crate::PassId::Geometry(entry) => Some(entry.slot()),
                _ => None,
            })
            .collect();
        for slot in [
            crate::PassSlot::DepthNormalPrepass,
            crate::PassSlot::DepthPyramid(0),
            crate::PassSlot::Opaque,
        ] {
            assert_eq!(
                slots.iter().filter(|&&timed| timed == slot).count(),
                1,
                "{slot:?} in frame {frame_id}"
            );
        }
        assert!(
            !passes.iter().any(|id| matches!(
                id,
                crate::PassId::Geometry(entry)
                    if matches!(
                        entry.slot(),
                        crate::PassSlot::Ssao
                            | crate::PassSlot::SsaoBlur
                            | crate::PassSlot::SsaoBlurHorizontal
                            | crate::PassSlot::OcclusionMetadata(_)
                    )
            ) || matches!(
                id,
                crate::PassId::Geometry(entry)
                    if matches!(entry.slot(), crate::PassSlot::DepthPyramid(level) if level > 0)
            )),
            "frame {frame_id} timed an occlusion stage: {passes:?}"
        );
    }
}

#[test]
fn retained_sdsm_selects_delayed_fit_and_same_frame_capture_then_invalidates_resize() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let (mut resident, mut presentation) = fixture(&context);
    assert_eq!(
        render(&context, &mut resident, &mut presentation, false),
        None
    );
    assert_eq!(
        render(&context, &mut resident, &mut presentation, false),
        None
    );
    let fit = render(&context, &mut resident, &mut presentation, false).unwrap();
    assert_eq!((fit.source_frame, fit.adopted_frame), (0, 2));
    let fit = render(&context, &mut resident, &mut presentation, true).unwrap();
    assert_eq!((fit.source_frame, fit.adopted_frame), (3, 3));
    let Resident::Shadowed(shadowed) = &resident else {
        panic!("shadow resident");
    };
    assert!(matches!(
        shadowed.depth_fitting_settings().unwrap().policy,
        AdoptionPolicy::QuantizedPerBound {
            latency_frames: 2,
            ..
        }
    ));
    presentation
        .resize(
            &context,
            Viewport {
                width: 32,
                height: 32,
            },
            Viewport {
                width: 32,
                height: 32,
            },
        )
        .unwrap();
    assert_eq!(
        render(&context, &mut resident, &mut presentation, false),
        None
    );
    let fit = render(&context, &mut resident, &mut presentation, true).unwrap();
    assert_eq!((fit.source_frame, fit.adopted_frame), (5, 5));
    let Resident::Shadowed(shadowed) = &mut resident else {
        panic!("shadow resident");
    };
    shadowed.set_depth_fitting(&context, None).unwrap();
    assert!(shadowed.last_depth_fit().is_none());
}

fn render(
    context: &GpuContext,
    resident: &mut Resident,
    presentation: &mut Presentation,
    capture: bool,
) -> Option<AdoptedFit> {
    render_frame(context, resident, presentation, (None, capture))
}

fn render_frame(
    context: &GpuContext,
    resident: &mut Resident,
    presentation: &mut Presentation,
    frame: (Option<u64>, bool),
) -> Option<AdoptedFit> {
    context.device().poll(wgpu::PollType::Poll).unwrap();
    let options = crate::tests::options();
    let size = presentation.scheduler.configuration().frame.size;
    let view = crate::OrbitCamera::new(options.pose, options.orbit)
        .unwrap()
        .view(
            options.camera,
            Viewport {
                width: size[0],
                height: size[1],
            },
        )
        .unwrap();
    assert!(
        resident
            .render_depth_fitted(
                context,
                &view,
                &presentation.targets,
                presentation.scheduler.encoding(),
                worldrunner_render_scene::shadows::sdsm::HostFrame {
                    source_frame: frame.0,
                    same_frame_capture: frame.1,
                    terms: &[],
                }
            )
            .unwrap()
            .is_some()
    );
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .unwrap();
    let Resident::Shadowed(shadowed) = resident else {
        panic!("shadow resident");
    };
    shadowed.last_depth_fit()
}

fn fixture(context: &GpuContext) -> (Resident, Presentation) {
    let scene = fitted_scene();
    assert!(Resident::new(context, &scene, None, crate::tests::CLAMP).is_err());
    let resident = Resident::new(
        context,
        &scene,
        Some(shadow_settings()),
        crate::tests::CLAMP,
    )
    .unwrap();
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let presentation = crate::presentation::fixtures::presentation(
        context,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        size,
    );
    (resident, presentation)
}

pub(crate) fn fitted_scene() -> worldrunner_render_plan::RenderScene {
    let base = source();
    let settings = SceneDepthFitting {
        near_step_mm: 100,
        far_step_mm: 1000,
        minimum_span_mm: 1000,
        minimum_span_policy: worldrunner_render_plan::SceneDepthMinimumSpan::ExtendNear,
        active_maximum_mm: None,
        splits: SceneDepthSplits::OverlapRecurrence {
            multiplier_micro: 2_000_000,
            overlap_micro: 200_000,
        },
        adoption: SceneDepthAdoption::QuantizedPerBound {
            latency_frames: 2,
            contraction_delay_ms: 100,
        },
    };
    let effects = base
        .effects()
        .unwrap()
        .clone()
        .with_depth_fitting(settings)
        .unwrap();
    base.with_objects_and_effects(base.geometry().objects().to_vec(), Some(effects))
        .unwrap()
}

#[test]
fn retained_settings_enable_fitting_without_resetting_host_frame_identity() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let scene = fitted_scene();
    let base = source();
    let mut resident = Resident::new(
        &context,
        &base,
        Some(shadow_settings()),
        crate::tests::CLAMP,
    )
    .unwrap();
    let mut presentation = crate::presentation::fixtures::presentation(
        &context,
        crate::presentation::COLOR,
        Viewport {
            width: 64,
            height: 64,
        },
    );
    super::retained::configure_effects(
        &context,
        &mut resident,
        &mut presentation,
        scene.effects().unwrap(),
    )
    .unwrap();
    let fit = render_frame(&context, &mut resident, &mut presentation, (Some(42), true)).unwrap();
    assert_eq!((fit.source_frame, fit.adopted_frame), (42, 42));
    super::retained::configure_effects(
        &context,
        &mut resident,
        &mut presentation,
        scene.effects().unwrap(),
    )
    .unwrap();
    let fit = render_frame(&context, &mut resident, &mut presentation, (Some(43), true)).unwrap();
    assert_eq!((fit.source_frame, fit.adopted_frame), (43, 43));
}

pub(crate) fn sky_ssr_source(velocity: bool) -> worldrunner_render_plan::RenderScene {
    use worldrunner_render_plan::*;
    let base = fitted_scene();
    let old = base.effects().unwrap();
    let effects = SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: *old.sky(),
        sun: *old.sun(),
        ambient: *old.ambient(),
        shadows: old.shadows().clone(),
        ssao: None,
        camera: *old.camera(),
        grading: *old.grading(),
        post: vec![],
        anti_alias: if velocity {
            SceneAntiAlias::taa(900_000)
        } else {
            SceneAntiAlias::Disabled
        },
    })
    .unwrap()
    .with_depth_fitting(*old.depth_fitting().unwrap())
    .unwrap()
    .with_ssr(SceneSsr {
        enabled: true,
        ..Default::default()
    })
    .unwrap()
    .with_atmosphere(SceneAtmosphere {
        celestial_composition: SceneCelestialComposition::Inherit,
        celestial_exposure_micro: None,
        background_depth_policy: SceneBackgroundDepthPolicy::FarPlane,
        scattering: None,
        horizon_radiance_micro: [2_000_000; 3],
        zenith_radiance_micro: [2_000_000; 3],
        gradient_exponent_micro: 1_000_000,
        sun_angular_radius_millidegrees: 0,
        fog: None,
        discs: vec![],
        meshes: vec![],
        background_distance_millimeters: 1_000_000,
    })
    .unwrap();
    base.with_objects_and_effects(base.geometry().objects().to_vec(), Some(effects))
        .unwrap()
}

#[test]
fn sky_ssr_interactive_and_same_frame_capture() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    for velocity in [false, true] {
        let scene = sky_ssr_source(velocity);
        let profile = crate::FrameProfile::Hdr {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
        };
        let mut resident =
            Resident::new(&context, &scene, Some(shadow_settings()), profile).unwrap();
        let size = Viewport {
            width: 8,
            height: 8,
        };
        let mut presentation = crate::presentation::fixtures::presentation_with_profile(
            &context,
            crate::presentation::COLOR,
            size,
            profile,
            scene.effects(),
        )
        .unwrap();
        assert_eq!(
            render(&context, &mut resident, &mut presentation, false),
            None
        );
        let fit = render(&context, &mut resident, &mut presentation, true).unwrap();
        assert_eq!(fit.source_frame, fit.adopted_frame);
    }
}

#[test]
fn shadowed_ssr_parameters_change_in_place_and_toggling_is_rejected() {
    use worldrunner_render_plan::SceneSsr;
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let scene = sky_ssr_source(false);
    let profile = crate::FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    let mut resident = Resident::new(&context, &scene, Some(shadow_settings()), profile).unwrap();
    let size = Viewport {
        width: 8,
        height: 8,
    };
    let mut presentation = crate::presentation::fixtures::presentation_with_profile(
        &context,
        crate::presentation::COLOR,
        size,
        profile,
        scene.effects(),
    )
    .unwrap();
    let effects = scene.effects().unwrap().clone();
    let ssr = *effects.ssr().unwrap();
    let nearer = effects
        .clone()
        .with_ssr(SceneSsr {
            max_distance_millimeters: 12_000,
            ..ssr
        })
        .unwrap();
    super::retained::configure_effects(&context, &mut resident, &mut presentation, &nearer)
        .unwrap();
    render(&context, &mut resident, &mut presentation, false);
    let off = effects
        .with_ssr(SceneSsr {
            enabled: false,
            ..ssr
        })
        .unwrap();
    assert!(
        super::retained::configure_effects(&context, &mut resident, &mut presentation, &off)
            .is_err()
    );
    render(&context, &mut resident, &mut presentation, false);
}
