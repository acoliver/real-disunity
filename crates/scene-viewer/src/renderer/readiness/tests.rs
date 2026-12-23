#[test]
fn baked_effect_edits_prepare_then_publish_through_the_shared_renderer() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let source = super::super::retained_tests::source();
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let profile = FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    let mut host = RetainedHost::new(
        source.clone(),
        crate::ViewerOptions {
            size: [64, 64],
            frame_profile: profile,
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut resident = Resident::new(&context, &source, None, profile).unwrap();
    let mut presentation = crate::presentation::fixtures::presentation_with_profile(
        &context,
        crate::presentation::COLOR,
        size,
        profile,
        source.effects(),
    )
    .unwrap();
    let mut streaming = Streaming::new(None, profile);
    let mut target = OffscreenTarget::new(context.device(), size).unwrap();
    for effects in baked_effects() {
        host.apply(RetainedUpdate::Settings(Box::new(effects.clone())))
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while host.ready_generation() != host.accepted_generation() {
            context.device().poll(wgpu::PollType::Poll).unwrap();
            host.stage_render();
            streaming
                .publish(
                    &context,
                    &mut resident,
                    &mut presentation,
                    &mut host.render,
                    None,
                )
                .unwrap();
            host.apply_render_effects();
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_configured(&presentation, &effects);
        draw(
            &context,
            &mut resident,
            &mut presentation,
            &host,
            &mut target,
        );
    }
}

#[test]
fn ssr_parameter_settings_publish_without_a_rebuild() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let effects = baked_effects()[1].clone();
    let base = super::super::retained_tests::source();
    let source = base
        .with_objects_and_effects(base.geometry().objects().to_vec(), Some(effects.clone()))
        .unwrap();
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let profile = FrameProfile::Hdr {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
    };
    let options = crate::ViewerOptions {
        size: [64, 64],
        frame_profile: profile,
        ..crate::tests::options()
    };
    let mut host = RetainedHost::new(source.clone(), options).unwrap();
    let mut resident = Resident::new(&context, &source, None, profile).unwrap();
    let mut presentation = crate::presentation::fixtures::presentation_with_profile(
        &context,
        crate::presentation::COLOR,
        size,
        profile,
        source.effects(),
    )
    .unwrap();
    let mut streaming = Streaming::new(None, profile);
    let mut target = OffscreenTarget::new(context.device(), size).unwrap();
    let ssr = *effects.ssr().unwrap();
    let next = effects
        .with_ssr(SceneSsr {
            max_distance_millimeters: 12_000,
            ..ssr
        })
        .unwrap();
    host.apply(RetainedUpdate::Settings(Box::new(next.clone())))
        .unwrap();
    host.stage_render();
    assert!(host.render.readiness.queue.back().unwrap().scene.is_none());
    host.stage_render();
    streaming
        .publish(
            &context,
            &mut resident,
            &mut presentation,
            &mut host.render,
            None,
        )
        .unwrap();
    host.apply_render_effects();
    assert_eq!(host.ready_generation(), host.accepted_generation());
    assert!(streaming.retired.is_empty(), "the resident scene was kept");
    assert_configured(&presentation, &next);
    draw(
        &context,
        &mut resident,
        &mut presentation,
        &host,
        &mut target,
    );
}

fn baked_effects() -> Vec<SceneEffects> {
    let base = crate::tests::scene(false).effects().unwrap().clone();
    let ssao = SceneEffects::new(SceneEffectsParts {
        water: None,
        sky: *base.sky(),
        sun: *base.sun(),
        ambient: *base.ambient(),
        shadows: base.shadows().clone(),
        camera: *base.camera(),
        grading: *base.grading(),
        post: vec![],
        anti_alias: *base.anti_alias(),
        ssao: Some(SceneSsao {
            receiver: worldrunner_render_plan::SceneSsaoReceiver::Nearest,
            depth_footprint: worldrunner_render_plan::SceneSsaoDepthFootprint::default(),
            kernel: SceneSsaoKernel::Hemisphere,
            filter: SceneSsaoFilter::DepthAwareBox,
            sample_count: 4,
            bias_millimeters: 1,
            radius_millimeters: 100,
            intensity_micro: 1_000_000,
            horizon_angle_millidegrees: 90_000,
        }),
    })
    .unwrap();
    let ssr = base
        .with_ssr(SceneSsr {
            enabled: true,
            max_steps: 8,
            traversal: SceneSsrTraversal::Grid,
            grid_domain: SceneSsrGridDomain::FullResolution,
            hit_facing: SceneSsrHitFacing::ShadingNormal,
            grid_level_count: None,
            max_distance_millimeters: 42_000,
            thickness_slope_micro: 20_000,
            origin_skip_pixels: 4,
            pass_behind_steps: 8,
            depth_relative_ao: true,
            roughness_pass_behind: None,
            roughness_fade_start_micro: Some(200_000),
            luminance_limit_milli: Some(2000),
            composition: SceneSsrComposition::ReplaceEnvironment,
            thickness_millimeters: 10,
            roughness_cutoff_micro: 1_000_000,
            roughness_cutoff_disabled: false,
            resolution_scale_micro: 500_000,
            radiance_rounding: SceneDownsampleRounding::Ceil,
            application_lod: SceneSsrLodMapping::CutoffNormalized,
            radiance_pyramid: SceneSsrPyramid::SixLevels,
        })
        .unwrap();
    vec![
        ssao,
        ssr,
        crate::tests::scene(true).effects().unwrap().clone(),
    ]
}

use super::*;
use crate::{FrameProfile, RetainedUpdate};
use worldrunner_render_plan::*;
use worldrunner_render_scene::Viewport;
use worldrunner_render_scene::{
    device::GpuContext,
    offscreen::{OffscreenTarget, RgbaImage},
};

pub(super) fn draw(
    context: &GpuContext,
    resident: &mut Resident,
    presentation: &mut Presentation,
    host: &RetainedHost,
    target: &mut OffscreenTarget,
) -> RgbaImage {
    let view = host.view().unwrap().unwrap();
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            resident.render(
                context,
                &view,
                &presentation.targets,
                encoder,
                presentation.scheduler.encoding(),
            )?;
            presentation.present(encoder, target.color_view())?;
            Ok::<_, ViewerError>(())
        })
        .unwrap();
    prepared.submit().unwrap().index().unwrap();
    target.read_rgba8(context).unwrap()
}

#[test]
fn pending_preparation_keeps_rendering_then_publishes_whole_generations() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_with_features_for_test(
        wgpu::Features::empty(),
    ))
    .unwrap();
    let source = super::super::retained_tests::source();
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let mut host = host(&source);
    let mut resident = Resident::new(&context, &source, None, crate::tests::CLAMP).unwrap();
    let mut presentation =
        crate::presentation::fixtures::presentation(&context, crate::presentation::COLOR, size);
    let mut streaming = Streaming::new(None, crate::tests::CLAMP);
    let mut target = OffscreenTarget::new(context.device(), size).unwrap();
    let before_view = host.view().unwrap().unwrap().view_matrix();
    let textures = host.scene().resources().textures().as_ptr();
    let meshes = host.scene().geometry().meshes().as_ptr();
    let send = enqueue_replacement(&mut host, &source);
    let replacement_textures = host.scene().resources().textures().as_ptr();
    let replacement_meshes = host.scene().geometry().meshes().as_ptr();
    assert_ne!(textures, replacement_textures);
    assert_ne!(meshes, replacement_meshes);
    assert_eq!(host.view().unwrap().unwrap().view_matrix(), before_view);
    let initial = keep_previous_generation(
        &context,
        &mut resident,
        &mut presentation,
        &mut host,
        &mut target,
        &mut streaming,
    );
    let old_submission = context.submission().submitted_serial();
    send.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while host.ready_generation() == 0 {
        context.device().poll(wgpu::PollType::Poll).unwrap();
        host.stage_render();
        streaming
            .publish(
                &context,
                &mut resident,
                &mut presentation,
                &mut host.render,
                None,
            )
            .unwrap();
        host.apply_render_effects();
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(host.view().unwrap().unwrap().view_matrix(), before_view);
    assert_replaced(&mut streaming, &host, old_submission);
    assert_ne!(
        draw(
            &context,
            &mut resident,
            &mut presentation,
            &host,
            &mut target
        ),
        initial
    );
    context.device().poll(wgpu::PollType::Poll).unwrap();
    host.stage_render();
    streaming
        .publish(
            &context,
            &mut resident,
            &mut presentation,
            &mut host.render,
            None,
        )
        .unwrap();
    host.apply_render_effects();
    assert_eq!(host.ready_generation(), 2);
    assert_ne!(host.view().unwrap().unwrap().view_matrix(), before_view);
    assert!(streaming.retired.is_empty());
}

fn enqueue_replacement(
    host: &mut RetainedHost,
    source: &RenderScene,
) -> std::sync::mpsc::SyncSender<()> {
    let mut textures = source.resources().textures().to_vec();
    textures[0] = SceneTexture::Texels {
        format: TexelFormat::Rgba8Unorm,
        color_space: TextureColorSpace::Srgb,
        width: 1,
        height: 1,
        mips: 1,
        bytes: vec![255, 0, 0, 255].into_boxed_slice(),
    };
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    host.preparation_hook = Some(Box::new(move || receive.recv().unwrap()));
    host.apply(RetainedUpdate::Resources {
        resources: SceneResources::new(textures, source.resources().materials().to_vec()).unwrap(),
        meshes: source.geometry().meshes().to_vec(),
    })
    .unwrap();
    let mut options = crate::tests::options();
    options.pose.eye_millimeters[0] += 10_000;
    host.apply(RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: options.pose,
        lens: options.camera,
    })
    .unwrap();
    send
}

fn host(source: &RenderScene) -> RetainedHost {
    RetainedHost::with_preparation_limit(
        source.clone(),
        crate::ViewerOptions {
            size: [64, 64],
            ..crate::tests::options()
        },
        2,
    )
    .unwrap()
}

fn assert_replaced(streaming: &mut Streaming, host: &RetainedHost, old_submission: u64) {
    assert_eq!(host.ready_generation(), 1);
    streaming.collect(old_submission - 1);
    assert_eq!(streaming.retired.len(), 1);
    assert_eq!(streaming.retired[0].0, old_submission);
}

fn assert_configured(presentation: &Presentation, effects: &SceneEffects) {
    assert_eq!(
        presentation.scheduler.configuration().ssao.as_ref(),
        effects.ssao()
    );
    assert_eq!(
        presentation.scheduler.configuration().ssr.as_ref(),
        effects.ssr()
    );
    assert_eq!(
        presentation.scheduler.configuration().water,
        effects.water_bodies()
    );
}

#[test]
fn asynchronous_rebuilds_complete_in_reverse_but_publish_in_order() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_with_features_for_test(
        wgpu::Features::empty(),
    ))
    .unwrap();
    let source = super::super::retained_tests::source();
    let mut host = host(&source);
    let mut resident = Resident::new(&context, &source, None, crate::tests::CLAMP).unwrap();
    let mut presentation = crate::presentation::fixtures::presentation(
        &context,
        crate::presentation::COLOR,
        Viewport {
            width: 64,
            height: 64,
        },
    );
    let mut streaming = Streaming::new(None, crate::tests::CLAMP);
    let (release, gate) = std::sync::mpsc::sync_channel(1);
    host.preparation_hook = Some(Box::new(move || gate.recv().unwrap()));
    for _ in 0..2 {
        host.apply(RetainedUpdate::Resources {
            resources: source.resources().clone(),
            meshes: source.geometry().meshes().to_vec(),
        })
        .unwrap();
    }
    host.stage_render();
    let second = host.render.readiness.queue[1]
        .scene
        .as_ref()
        .unwrap()
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap()
        .unwrap();
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    send.send(Ok(second)).unwrap();
    host.stage_render();
    host.render.readiness.queue[1].scene = Some(receive);
    host.stage_render();
    streaming
        .publish(
            &context,
            &mut resident,
            &mut presentation,
            &mut host.render,
            None,
        )
        .unwrap();
    host.apply_render_effects();
    assert_eq!(host.ready_generation(), 0);
    release.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while host.ready_generation() == 0 {
        context.device().poll(wgpu::PollType::Poll).unwrap();
        host.stage_render();
        streaming
            .publish(
                &context,
                &mut resident,
                &mut presentation,
                &mut host.render,
                None,
            )
            .unwrap();
        host.apply_render_effects();
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }

    assert_eq!(host.ready_generation(), 1);
    assert_eq!(host.preparations_in_flight(), 1);
    host.stage_render();
    streaming
        .publish(
            &context,
            &mut resident,
            &mut presentation,
            &mut host.render,
            None,
        )
        .unwrap();
    host.apply_render_effects();
    assert_eq!(host.ready_generation(), 2);
}

fn keep_previous_generation(
    context: &GpuContext,
    resident: &mut Resident,
    presentation: &mut Presentation,
    host: &mut RetainedHost,
    target: &mut OffscreenTarget,
    streaming: &mut Streaming,
) -> RgbaImage {
    let initial = draw(context, resident, presentation, host, target);
    let before_view = host.view().unwrap().unwrap().view_matrix();
    let replacement_textures = host.scene().resources().textures().as_ptr();
    let replacement_meshes = host.scene().geometry().meshes().as_ptr();
    for _ in 0..3 {
        context.device().poll(wgpu::PollType::Poll).unwrap();
        host.stage_render();
        streaming
            .publish(context, resident, presentation, &mut host.render, None)
            .unwrap();
        host.apply_render_effects();
        assert_eq!(host.ready_generation(), 0);
        assert_eq!(host.view().unwrap().unwrap().view_matrix(), before_view);
        assert_eq!(
            host.scene().resources().textures().as_ptr(),
            replacement_textures
        );
        assert_eq!(
            host.scene().geometry().meshes().as_ptr(),
            replacement_meshes
        );
        assert_eq!(draw(context, resident, presentation, host, target), initial);
    }
    initial
}

fn stream_overlay(
    revision: u64,
    needs_depth: bool,
) -> worldrunner_render_scene::simulation::UiOverlay {
    use std::num::NonZeroU64;
    use worldrunner_world_simulation::ui::{
        UiStreamFrame, UiStreamFrameKey, UiStreamImageId,
        presentation::{UiDraw, UiDrawKind, UiPresentation},
    };

    let id = UiStreamImageId(9);
    let frame = UiStreamFrame::new(
        UiStreamFrameKey {
            id,
            revision: NonZeroU64::new(revision).unwrap(),
        },
        glam::UVec2::new(4, 4),
        [16, 4, 4].map(|length| std::sync::Arc::new(vec![u8::try_from(revision).unwrap(); length])),
    )
    .unwrap();
    let mut ui = UiPresentation::default();
    ui.streams.insert(id, frame.clone());
    ui.draws.push(UiDraw {
        canvas_camera: None,
        kind: UiDrawKind::StreamImage(frame.key()),
        depth_test: false,
        triangle_uv: None,
        corners: [[8., 8., 0.], [24., 8., 0.], [24., 24., 0.], [8., 24., 0.]],
        uv_rect: [0., 0., 1., 1.],
        color: [1.; 4],
        desaturation: 0.,
        gamma: 1.,
        extra_uv: [worldrunner_world_simulation::ui::UiExtraUv::default(); 4],
        distance_field: None,
        corner_colors: None,
        texture: None,
        material: None,
        sorting_layer: 0,
        sorting_order: 0,
        hierarchy_order: 0,
        pop_of: None,
        clip_rect: [0, 0, 64, 64],
    });
    if needs_depth {
        ui.draws.push(UiDraw {
            kind: UiDrawKind::Graphic,
            depth_test: true,
            hierarchy_order: 1,
            texture: None,
            ..ui.draws[0].clone()
        });
    }
    worldrunner_render_scene::simulation::UiOverlay::from_presentation(
        &ui,
        &std::collections::BTreeMap::default(),
        &worldrunner_world_simulation::ui::presentation::UiLayers::default(),
    )
    .unwrap()
}

fn prepare_stream_frame(
    context: &GpuContext,
    resident: &mut Resident,
    presentation: &mut Presentation,
    host: &RetainedHost,
) -> worldrunner_render_gpu::submission::PreparedFrame {
    let view = host.view().unwrap().unwrap();
    context
        .submission()
        .prepare(context.device(), |encoder, _| {
            resident.render(
                context,
                &view,
                &presentation.targets,
                encoder,
                presentation.scheduler.encoding(),
            )?;
            Ok::<_, ViewerError>(())
        })
        .unwrap()
}

/// Waits until every submission on `context` has run on the GPU.
fn settle(context: &GpuContext) {
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .unwrap();
}

#[test]
fn stream_plane_backpressure_defers_depth_change_until_the_slot_is_released() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
    let source = super::super::retained_tests::source();
    let size = Viewport {
        width: 64,
        height: 64,
    };
    let mut host = RetainedHost::new(
        source.clone(),
        crate::ViewerOptions {
            size: [64, 64],
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut resident = Resident::new(&context, &source, None, crate::tests::CLAMP).unwrap();
    let mut presentation =
        crate::presentation::fixtures::presentation(&context, crate::presentation::COLOR, size);
    let mut streaming = Streaming::new(None, crate::tests::CLAMP);

    // Preparation runs off-thread, so one `publish` call need not install the update; drain to
    // the accepted generation so each snapshot below holds the revision it names.
    let drain = |host: &mut RetainedHost,
                 streaming: &mut Streaming,
                 resident: &mut Resident,
                 presentation: &mut Presentation| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while host.render.readiness.published != host.accepted_generation() {
            context.device().poll(wgpu::PollType::Poll).unwrap();
            host.stage_render();
            streaming
                .publish(&context, resident, presentation, &mut host.render, None)
                .unwrap();
            host.apply_render_effects();
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        host.stage_render();
        assert!(host.render.readiness.queue.is_empty());
    };
    // Each revision is published and its frame finished before the next one, so the only thing
    // holding the two plane sets below is the retained overlay snapshots, not GPU timing.
    let mut held = Vec::new();
    for revision in [1, 2] {
        host.apply(RetainedUpdate::Ui(std::sync::Arc::new(stream_overlay(
            revision, false,
        ))))
        .unwrap();
        drain(&mut host, &mut streaming, &mut resident, &mut presentation);
        held.push(
            worldrunner_render_scene::test_support::retain_ui_overlay_snapshot(
                resident.scene_mut(),
            )
            .unwrap(),
        );
        prepare_stream_frame(&context, &mut resident, &mut presentation, &host)
            .submit()
            .unwrap()
            .index()
            .unwrap();
        settle(&context);
    }
    assert!(!std::sync::Arc::ptr_eq(&held[0], &held[1]));

    let configured_depth = presentation.scheduler.configuration().ui_depth;
    host.apply(RetainedUpdate::Ui(std::sync::Arc::new(stream_overlay(
        3, true,
    ))))
    .unwrap();
    let accepted = host.accepted_generation();
    let ready = host.ready_generation();
    let published = host.render.readiness.published;
    // Several settled rounds, so a deferral cannot be mistaken for unfinished preparation.
    for _ in 0..8 {
        settle(&context);
        host.stage_render();
        streaming
            .publish(
                &context,
                &mut resident,
                &mut presentation,
                &mut host.render,
                None,
            )
            .unwrap();
        host.apply_render_effects();
    }
    assert_eq!(host.ready_generation(), ready);
    assert_eq!(host.render.readiness.published, published);
    host.stage_render();
    assert_eq!(
        host.render.readiness.queue.front().unwrap().generation,
        accepted
    );
    assert_eq!(
        presentation.scheduler.configuration().ui_depth,
        configured_depth
    );

    drop(held.remove(0));
    drain(&mut host, &mut streaming, &mut resident, &mut presentation);
    assert_eq!(host.render.readiness.published, accepted);
    assert!(presentation.scheduler.configuration().ui_depth);
}

struct ContourRig {
    context: GpuContext,
    host: RetainedHost,
    resident: Resident,
    presentation: Presentation,
    streaming: Streaming,
    target: OffscreenTarget,
}

impl ContourRig {
    fn new(shadows: Option<worldrunner_render_scene::shadows::DirectionalShadowSettings>) -> Self {
        let context = GpuContext::shared_for_test_with_features(wgpu::Features::empty()).unwrap();
        let source = super::super::retained_tests::source();
        let size = Viewport {
            width: 64,
            height: 64,
        };
        let profile = FrameProfile::Hdr {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
        };
        let options = crate::ViewerOptions {
            size: [64, 64],
            frame_profile: profile,
            ..crate::tests::options()
        };
        Self {
            host: RetainedHost::new(source.clone(), options).unwrap(),
            resident: Resident::new(&context, &source, shadows, profile).unwrap(),
            presentation: crate::presentation::fixtures::presentation_with_profile(
                &context,
                crate::presentation::COLOR,
                size,
                profile,
                source.effects(),
            )
            .unwrap(),
            streaming: Streaming::new(shadows, profile),
            target: OffscreenTarget::new(context.device(), size).unwrap(),
            context,
        }
    }

    /// Publishes the front generation only, so a test can look between two queued updates.
    fn publish_front(&mut self) {
        self.host.stage_render();
        self.streaming
            .publish(
                &self.context,
                &mut self.resident,
                &mut self.presentation,
                &mut self.host.render,
                None,
            )
            .unwrap();
        self.host.apply_render_effects();
    }

    fn frame(&mut self) -> RgbaImage {
        draw(
            &self.context,
            &mut self.resident,
            &mut self.presentation,
            &self.host,
            &mut self.target,
        )
    }

    fn contours(&mut self) -> SceneContours {
        self.resident.scene_mut().contours().clone()
    }

    fn members(&mut self) -> usize {
        self.resident.scene_mut().contour_member_count()
    }

    fn reserves_ids(&self) -> bool {
        self.presentation.scheduler.configuration().contour_ids
    }
}

/// `base` with style 1 drawn four reference pixels wide in `color_micro`.
fn contour_effects(base: &SceneEffects, color_micro: [u32; 4]) -> SceneEffects {
    let mut styles = vec![None; 256];
    styles[1] = Some(SceneContourStyle {
        size_micro: 4_000_000,
        color_micro,
        ..SceneContourStyle::default()
    });
    base.clone()
        .with_contours(SceneContours::new([64, 64], styles).unwrap())
        .unwrap()
}

#[test]
fn settings_install_contour_styles_before_member_edits() {
    const RED: [u32; 4] = [1_000_000, 0, 0, 1_000_000];
    const BLUE: [u32; 4] = [0, 0, 1_000_000, 1_000_000];
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    for shadows in [None, Some(super::super::retained_tests::shadow_settings())] {
        let mut rig = ContourRig::new(shadows);
        let id = crate::ObjectId(0);
        let base = rig.host.scene().effects().unwrap().clone();
        let plain = rig.host.object(id).unwrap();
        let handle = rig.resident.scene_mut().instance_handles().next();
        let baseline = rig.frame();
        assert!(!rig.reserves_ids());

        let red = contour_effects(&base, RED);
        rig.host
            .apply(RetainedUpdate::Settings(Box::new(red.clone())))
            .unwrap();
        rig.host
            .apply(RetainedUpdate::Replace {
                id,
                object: plain.with_contour_id(1),
            })
            .unwrap();
        assert_eq!(rig.host.preparations_in_flight(), 2);

        rig.publish_front();
        assert_eq!(rig.host.ready_generation(), 1);
        assert_eq!(&rig.contours(), red.contours());
        assert!(rig.reserves_ids());
        assert_eq!(rig.members(), 0, "the object is still ID zero");

        rig.publish_front();
        assert_eq!(rig.host.ready_generation(), 2);
        assert_eq!(rig.members(), 1);
        assert_eq!(rig.resident.scene_mut().instance_handles().next(), handle);
        let outlined = rig.frame();
        assert_ne!(outlined, baseline, "an active member draws an outline");

        let blue = contour_effects(&base, BLUE);
        rig.host
            .apply(RetainedUpdate::Settings(Box::new(blue.clone())))
            .unwrap();
        rig.publish_front();
        assert_eq!(&rig.contours(), blue.contours());
        assert_ne!(rig.frame(), outlined, "the live style's new colour draws");

        assert!(
            rig.host
                .apply(RetainedUpdate::Settings(Box::new(base.clone())))
                .is_err(),
            "a table cannot drop an ID an object still uses"
        );

        rig.host
            .apply(RetainedUpdate::Replace { id, object: plain })
            .unwrap();
        rig.publish_front();
        assert_eq!(rig.members(), 0);
        assert!(rig.reserves_ids(), "reservation follows the table");
        assert_eq!(rig.frame(), baseline, "no members means no outline");
        assert!(rig.streaming.retired.is_empty(), "the resident was kept");
    }
}
