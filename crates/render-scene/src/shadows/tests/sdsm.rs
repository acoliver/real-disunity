mod depth_reuse;
mod game_targets;
pub(super) use game_targets::route_writer;
mod gaps;
mod history;
mod ssr;
mod velocity;
use super::*;
use crate::draw::PreparedScene;
use crate::offscreen::OffscreenTarget;
use crate::shadows::ShadowedTarget;
use crate::shadows::cascades::{CascadeScene, CascadeViews};
use worldrunner_render_shadow::{DepthRange, RangeFit};
pub(super) fn policy() -> RangeFit {
    RangeFit {
        near_step: 0.1,
        far_step: 1.0,
        minimum_span: 1.0,
        minimum_span_policy: worldrunner_render_shadow::MinimumSpanPolicy::ExtendNear,
        active_maximum: None,
        split_lambda: 0.5,
        split_policy: worldrunner_render_shadow::SplitPolicy::Practical,
    }
}
#[test]
fn depth_fit_keeps_offscreen_casters_and_rescales_bias_with_extent() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[1_500, 0, 2_000]], 600_000, None);
    let renderer = shadowed(&context, &source, settings()).unwrap();
    let mut fits = Vec::new();
    for far in [10.0, 18.0] {
        let mut fit = CascadeViews::new(
            &renderer.gpu,
            &view(),
            source.effects().unwrap(),
            settings(),
            Vec3::new(0.6, 0.0, 0.8),
        )
        .unwrap();
        fit.refit_depth(
            &renderer.gpu,
            &view(),
            settings(),
            Vec3::new(0.6, 0.0, 0.8),
            (DepthRange::Receivers { near: 1.0, far }, policy()),
        )
        .unwrap();
        assert!(fit.camera_splits);
        let matrix = fit.matrices[0];
        let rows = matrix.transpose();
        let texel_width = 2.0 / (rows.x_axis.truncate().length() * 512.0);
        let bias_texels = fit.depth_bias[0] / rows.z_axis.truncate().length() / texel_width;
        let expected = settings().depth_bias * settings().depth_half_extent_meters * 512.0
            / settings().half_extent_meters;
        assert!((bias_texels - expected).abs() < 1e-5);
        fits.push(matrix);
    }
    assert_ne!(fits[0], fits[1]);
}
/// The fitted constructor scans casters once, against the final splits. Its result must equal
/// declared cascades refitted afterwards, with and without receivers and for both split policies.
#[test]
fn fitted_cascades_equal_declared_cascades_refitted() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[1_500, 0, 2_000], [-800, 300, 4_000]], 600_000, None);
    let renderer = shadowed(&context, &source, settings()).unwrap();
    let sun = Vec3::new(0.6, 0.0, 0.8);
    let recurrence = RangeFit {
        split_policy: worldrunner_render_shadow::SplitPolicy::OverlapRecurrence {
            multiplier: 2.0,
            overlap: 0.2,
        },
        ..policy()
    };
    let ranges = [
        DepthRange::Receivers {
            near: 1.0,
            far: 10.0,
        },
        DepthRange::Receivers {
            near: 2.5,
            far: 18.0,
        },
        DepthRange::EmptyDepth,
    ];
    for fitting in ranges
        .into_iter()
        .flat_map(|range| [(range, policy()), (range, recurrence)])
    {
        let mut expected = CascadeViews::new(
            &renderer.gpu,
            &view(),
            source.effects().unwrap(),
            settings(),
            sun,
        )
        .unwrap();
        expected
            .refit_depth(&renderer.gpu, &view(), settings(), sun, fitting)
            .unwrap();
        let fitted = CascadeViews::fitted(
            CascadeScene {
                gpu: &renderer.gpu,
                effects: source.effects().unwrap(),
            },
            &view(),
            settings(),
            sun,
            fitting,
        )
        .unwrap();
        assert_eq!(snapshot(&fitted), snapshot(&expected), "{fitting:?}");
    }
}

fn snapshot(views: &CascadeViews) -> String {
    let bits = |values: &[f32]| values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
    let matrices: Vec<_> = views
        .matrices
        .iter()
        .map(|m| bits(&m.to_cols_array()))
        .collect();
    format!(
        "{matrices:?} {:?} {:?} {:?} {:?} {:?} {} {} {:?}",
        bits(&views.depth_bias),
        bits(&views.splits),
        bits(&[views.near, views.blend, views.multiplier]),
        bits(&views.view_depth.to_array()),
        views.recurrence,
        views.camera_splits,
        views.no_receivers,
        views.matrices.len(),
    )
}

#[test]
fn empty_depth_has_explicit_zero_receiver_uniform() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[], 600_000, None);
    let renderer = shadowed(&context, &source, settings()).unwrap();
    let mut fit = CascadeViews::new(
        &renderer.gpu,
        &view(),
        source.effects().unwrap(),
        settings(),
        Vec3::new(0.6, 0.0, 0.8),
    )
    .unwrap();
    fit.refit_depth(
        &renderer.gpu,
        &view(),
        settings(),
        Vec3::new(0.6, 0.0, 0.8),
        (DepthRange::EmptyDepth, policy()),
    )
    .unwrap();
    let empty = resources::uniform_bytes(&fit, settings());
    assert_eq!(&empty[272..276], &0.0_f32.to_le_bytes());
    assert!(fit.no_receivers);
}

#[test]
fn gpu_depth_fitted_shadow_retains_camera_invisible_caster() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[1_500, 0, 2_000]], 600_000, None);
    let view = SceneView::new(
        crate::CameraPose {
            eye_millimeters: [0, -4_000, 1_500],
            target_millimeters: [0, 0, 0],
        },
        SceneCamera {
            vertical_fov_millidegrees: 30_000,
            ..*source.effects().unwrap().camera()
        },
        view().viewport(),
    )
    .unwrap();
    let mut renderer = shadowed(&context, &source, settings()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let caster = renderer.scene_mut().instance_handles().nth(1).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    let fitted = crate::shadows::sdsm::AdoptedFit {
        source_frame: 1,
        adopted_frame: 1,
        depth: DepthRange::Receivers {
            near: 0.1,
            far: 10.0,
        },
    };
    let mut pixels = Vec::new();
    for visible in [true, false] {
        renderer
            .scene_mut()
            .set_instance_visible(caster, visible)
            .unwrap();
        let frame = context
            .submission()
            .prepare(context.device(), |encoder, _| {
                encode_depth_fitted(
                    &mut renderer,
                    &mut scheduler,
                    (&context, &view),
                    (&target.color_attachment(), &target.depth_attachment()),
                    encoder,
                    (fitted, policy()),
                )
            })
            .unwrap();
        frame.submit().unwrap().index().unwrap();
        pixels.push(target.read_rgba8(&context).unwrap());
        if visible {
            assert_eq!(renderer.view_stats().culled, 1);
            assert_eq!(renderer.shadow_view_stats().drawn_per_lod, vec![2]);
        }
    }
    assert!(
        i16::from(at_view(&pixels[1], Vec3::ZERO, &view))
            - i16::from(at_view(&pixels[0], Vec3::ZERO, &view))
            > 40
    );
}
#[test]
fn gpu_stock_sdsm_capture_and_interactive_latency_render_the_adopted_fit() {
    use crate::shadows::sdsm::{AdoptionPolicy, SdsmSettings};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let source = scene(&[[0, 0, 1_000]], 600_000, None);
    let view = view();
    let mut target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    let mut renderer = shadowed_hdr(&context, &source, settings()).unwrap();
    let mut scheduler = HdrScheduler::new(&context, &source, &view);
    let mut outputs = Vec::new();
    for adoption in [
        AdoptionPolicy::SameFrameCapture,
        AdoptionPolicy::Interactive {
            latency_frames: 2,
            contraction_frames: 0,
        },
    ] {
        renderer
            .set_depth_fitting(
                &context,
                Some(SdsmSettings {
                    policy: adoption,
                    range: policy(),
                }),
            )
            .unwrap();
        let fit = adopted_stock_fit(&mut renderer, &mut scheduler, (&context, &view), adoption);
        assert_eq!(fit.source_frame, 10);
        assert_eq!(
            fit.adopted_frame,
            if adoption == AdoptionPolicy::SameFrameCapture {
                10
            } else {
                12
            }
        );
        assert!(
            matches!(fit.depth, DepthRange::Receivers { near, far } if near > 0.1 && far < 100.0)
        );
        let actual = scheduler.read(&context, &mut target);
        assert_fitted_pixels(
            (&mut renderer, &mut scheduler),
            (&context, &view),
            &mut target,
            fit,
            &actual,
        );
        outputs.push(actual);
    }
    assert_eq!(outputs[0].pixels, outputs[1].pixels);
    assert_ne!(
        outputs[0].pixels,
        capture_scene_shadowed(&context, &source, &view, settings())
            .unwrap()
            .pixels
    );
    let baseline = capture_scene(&context, &source, &view).unwrap();
    assert_shadow(&outputs[0], &baseline, Vec3::new(-0.75, 0.0, 0.0));
    renderer.set_depth_fitting(&context, None).unwrap();
    let disabled = scheduler.render(&mut renderer, &context, &view, &mut target);
    assert_eq!(
        disabled.pixels,
        capture_scene_shadowed(&context, &source, &view, settings())
            .unwrap()
            .pixels
    );
}

fn adopted_stock_fit(
    renderer: &mut ShadowedScene,
    scheduler: &mut HdrScheduler,
    (context, view): (&GpuContext, &SceneView),
    adoption: crate::shadows::sdsm::AdoptionPolicy,
) -> crate::shadows::sdsm::AdoptedFit {
    use crate::shadows::sdsm::AdoptionPolicy;
    let first = renderer
        .render_depth_fitted_host(
            context,
            view,
            crate::compositor::ColorDepth {
                color: &scheduler.color,
                depth: &scheduler.depth,
            },
            crate::shadows::sdsm::HostFrame {
                source_frame: Some(10),
                same_frame_capture: false,
                terms: &[],
            },
            &mut scheduler.frame,
        )
        .unwrap()
        .fit;
    if adoption == AdoptionPolicy::SameFrameCapture {
        assert_eq!(first.unwrap().source_frame, 10);
        first.unwrap()
    } else {
        assert!(first.is_none());
        context.submission().wait_submitted().unwrap();
        context
            .device()
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .expect("SDSM interactive frame 10 GPU work did not finish within 30 seconds");
        assert!(
            renderer
                .render_depth_fitted_host(
                    context,
                    view,
                    crate::compositor::ColorDepth {
                        color: &scheduler.color,
                        depth: &scheduler.depth
                    },
                    crate::shadows::sdsm::HostFrame {
                        source_frame: Some(11),
                        same_frame_capture: false,
                        terms: &[]
                    },
                    &mut scheduler.frame
                )
                .unwrap()
                .fit
                .is_none()
        );
        renderer
            .render_depth_fitted_host(
                context,
                view,
                crate::compositor::ColorDepth {
                    color: &scheduler.color,
                    depth: &scheduler.depth,
                },
                crate::shadows::sdsm::HostFrame {
                    source_frame: Some(12),
                    same_frame_capture: false,
                    terms: &[],
                },
                &mut scheduler.frame,
            )
            .unwrap()
            .fit
            .unwrap()
    }
}

fn assert_fitted_pixels(
    (renderer, scheduler): (&mut ShadowedScene, &mut HdrScheduler),
    (context, view): (&GpuContext, &SceneView),
    target: &mut OffscreenTarget,
    fit: crate::shadows::sdsm::AdoptedFit,
    actual: &RgbaImage,
) {
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            encode_depth_fitted(
                renderer,
                &mut scheduler.frame,
                (context, view),
                (&scheduler.color, &scheduler.depth),
                encoder,
                (fit, policy()),
            )?;
            scheduler
                .frame
                .encode_output(encoder, target.color_view())?;
            target.encode_readback(encoder)?;
            Ok::<_, ShadowError>(())
        })
        .unwrap();
    let image = target
        .read_encoded(context, prepared.submit().unwrap().index().unwrap())
        .unwrap();
    assert_eq!(actual.pixels, image.pixels);
}

#[test]
fn gpu_stock_sdsm_capture_reuses_hdr_ssao_and_reflection_metadata() {
    use crate::shadows::sdsm::{AdoptionPolicy, SdsmSettings};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (mut frame, mut renderer) = screen_renderers(&context);
    for adoption in [
        AdoptionPolicy::SameFrameCapture,
        AdoptionPolicy::Interactive {
            latency_frames: 2,
            contraction_frames: 0,
        },
    ] {
        renderer
            .set_depth_fitting(
                &context,
                Some(SdsmSettings {
                    policy: adoption,
                    range: policy(),
                }),
            )
            .unwrap();
        let color = AttachmentView::new(
            ResourceRef::new("scene color"),
            frame.targets().scene().texture(),
        )
        .unwrap();
        let depth = AttachmentView::new(
            ResourceRef::new("scene depth"),
            frame.targets().depth().texture(),
        )
        .unwrap();
        let source_before = frame.depth_statistics_source().unwrap().unwrap();
        crate::scene_metadata::EXECUTED_PASSES.with_borrow_mut(Vec::clear);
        let fit = renderer
            .render_depth_fitted_host(
                &context,
                &view(),
                crate::compositor::ColorDepth {
                    color: &color,
                    depth: &depth,
                },
                crate::shadows::sdsm::HostFrame {
                    source_frame: Some(3),
                    same_frame_capture: false,
                    terms: &[],
                },
                &mut frame,
            )
            .unwrap()
            .fit;
        if adoption == AdoptionPolicy::SameFrameCapture {
            assert_eq!(fit.unwrap().source_frame, 3);
        }
        crate::scene_metadata::EXECUTED_PASSES.with_borrow(|passes| {
            for slot in [
                worldrunner_render_post::PassSlot::DepthNormalPrepass,
                worldrunner_render_post::PassSlot::DepthPyramid(0),
            ] {
                assert_eq!(
                    passes.iter().filter(|&&pass| pass == slot).count(),
                    1,
                    "duplicate producer: {slot:?}"
                );
            }
        });
        let source_after = frame.depth_statistics_source().unwrap().unwrap();
        assert_eq!(source_before.0.texture(), source_after.0.texture());
        assert_eq!(source_before.1.texture(), source_after.1.texture());
    }
}

pub(super) fn screen_renderers(
    context: &GpuContext,
) -> (crate::compositor::FrameRenderer, ShadowedScene) {
    let source = screen_source();
    let size = [view().viewport().width, view().viewport().height];
    let frame = crate::compositor::FrameRenderer::hdr(
        context,
        size,
        OffscreenTarget::COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        source.effects(),
    )
    .unwrap();
    let renderer = ShadowedScene::new(
        context,
        PreparedScene::new(&source).unwrap(),
        settings(),
        ShadowedTarget::new(wgpu::TextureFormat::Rgba16Float, 1),
    )
    .unwrap();
    (frame, renderer)
}

fn screen_source() -> RenderScene {
    let base = scene(&[[0, 0, 1000]], 600_000, None);
    let mut parts = fixture::effects_parts(600_000);
    parts.ssao = Some(SceneSsao {
        receiver: worldrunner_render_plan::SceneSsaoReceiver::Nearest,
        depth_footprint: worldrunner_render_plan::SceneSsaoDepthFootprint::default(),
        kernel: worldrunner_render_plan::SceneSsaoKernel::Hemisphere,
        filter: worldrunner_render_plan::SceneSsaoFilter::DepthAwareBox,
        radius_millimeters: 2000,
        intensity_micro: 1_000_000,
        sample_count: 16,
        bias_millimeters: 10,
        horizon_angle_millidegrees: 90_000,
    });
    parts.water = Some(SceneWaterBody {
        material: worldrunner_render_plan::SceneWaterSettings::STOCK,
        surface: worldrunner_render_plan::SceneWaterSurface::Rectangle,
        flow_millimeters_per_second: [0; 2],
        height_millimeters: -100,
        color_micro: [50_000, 200_000, 250_000],
        absorption_micro: [300_000, 100_000, 50_000],
        roughness_micro: 200_000,
        east_min_millimeters: -3_000,
        north_min_millimeters: -3_000,
        east_extent_millimeters: 6_000,
        north_extent_millimeters: 6_000,
    });
    let effects = SceneEffects::new(parts)
        .unwrap()
        .with_ssr(SceneSsr {
            enabled: true,
            max_steps: 32,
            thickness_millimeters: 100,
            roughness_cutoff_micro: 600_000,
            resolution_scale_micro: 500_000,
            ..Default::default()
        })
        .unwrap();
    RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: base.geometry().clone(),
        terrain: None,
        effects: Some(effects),
    })
    .unwrap()
}

/// A same-frame depth-fitted capture of a scene with SSAO, stock water, enabled reflections and
/// terrain, through a renderer whose game draws all three stock surfaces itself. The capture
/// contract must name only what the frame still writes once the stock resources are gone.
#[test]
fn gpu_sdsm_capture_with_game_replacing_water_reflections_and_terrain() {
    use crate::compositor::StockReplacement;
    use crate::shadows::sdsm::{AdoptionPolicy, SdsmSettings};
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let base = super::terrain::terrain_scene(&scene(&[[0, 0, 1000]], 600_000, None), true, false);
    let mut parts = fixture::effects_parts(600_000);
    parts.ssao = Some(crate::ssr::neutral_ao());
    parts.water = Some(unsupported_water_body());
    let effects = SceneEffects::new(parts)
        .unwrap()
        .with_ssr(SceneSsr {
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    let source = RenderScene::new(SceneParts {
        resources: base.resources().clone(),
        geometry: base.geometry().clone(),
        terrain: base.terrain().cloned(),
        effects: Some(effects),
    })
    .unwrap();
    let view = view();
    let replaces = StockReplacement::TERRAIN_SURFACE
        .union(StockReplacement::WATER)
        .union(StockReplacement::REFLECTIONS);
    let mut frame = super::shadowed_capture::frame_declaring(&context, &source, &view, replaces);
    let mut renderer = shadowed_hdr(&context, &source, settings()).unwrap();
    renderer
        .set_depth_fitting(
            &context,
            Some(SdsmSettings {
                policy: AdoptionPolicy::SameFrameCapture,
                range: policy(),
            }),
        )
        .unwrap();
    let color = AttachmentView::new(
        ResourceRef::new("scene color"),
        frame.targets().scene().texture(),
    )
    .unwrap();
    let depth = AttachmentView::new(
        ResourceRef::new("scene depth"),
        frame.targets().depth().texture(),
    )
    .unwrap();
    let fitted = renderer.render_depth_fitted_host(
        &context,
        &view,
        crate::compositor::ColorDepth {
            color: &color,
            depth: &depth,
        },
        crate::shadows::sdsm::HostFrame {
            source_frame: Some(0),
            same_frame_capture: true,
            terms: &[],
        },
        &mut frame,
    );
    let fitted = fitted.expect("depth-fitted capture with replaced stock surfaces");
    assert_eq!(fitted.fit.unwrap().source_frame, 0);
}
