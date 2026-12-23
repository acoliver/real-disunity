use super::*;
use crate::compositor::ConfiguredFrameRenderer;
use crate::shadows::sdsm::{AdoptionPolicy, HostFrame};
use crate::shadows::{ShadowError, ShadowedScene};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::FrameError::MeshAlphaNotConfigured;
use worldrunner_render_program::unity::offscreen::{OffscreenState, frame::OffscreenFrame};
use worldrunner_render_program::unity::runtime::{ProgramArena, ProgramRuntime};

#[test]
fn ssr_blend_configured_fitted_capture_requires_mesh_alpha() {
    assert_fitted_refusal(AdoptionPolicy::SameFrameCapture);
}

#[test]
fn ssr_blend_configured_interactive_fit_requires_mesh_alpha() {
    assert_fitted_refusal(AdoptionPolicy::Interactive {
        latency_frames: 2,
        contraction_frames: 0,
    });
}

fn assert_fitted_refusal(policy: AdoptionPolicy) {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let scene = super::super::fitted_shadows::source(true, true, true);
    let mut shadow = super::super::fitted_shadows::fitted_scene(&context, &scene);
    let settings = crate::shadows::sdsm::SdsmSettings {
        policy,
        ..shadow.depth_fitting_settings().unwrap()
    };
    shadow.set_depth_fitting(&context, Some(settings)).unwrap();
    let at = view(
        CameraPose {
            eye_millimeters: [0, -1000, 6000],
            target_millimeters: [0, 0, 0],
        },
        TARGET,
    );
    let (mut allowed, mut refused) = renderers(&context);
    let [color, depth] = configured_attachments(&allowed);
    let capture = policy == AdoptionPolicy::SameFrameCapture;
    let mut render = |source_frame| {
        allowed
            .encoding()
            .render_depth_fitted(
                &context,
                &at,
                ColorDepth {
                    color: &color,
                    depth: &depth,
                },
                HostFrame {
                    source_frame: Some(source_frame),
                    same_frame_capture: capture,
                    terms: &[],
                },
                &mut shadow,
            )
            .unwrap()
            .fit
    };
    let first = render(0);
    let (fit, next_frame) = if capture {
        (first, 1)
    } else {
        assert!(first.is_none());
        context.submission().wait_submitted().unwrap();
        context
            .device()
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .unwrap();
        (render(2), 3)
    };
    let fit = fit.expect("a completed reduction gives the blended receiver a fitted range");
    let _arena = queue_offscreen(&context, &mut refused, &mut shadow);
    let [color, depth] = configured_attachments(&refused);
    let before = context.submission().submitted_serial();
    let result = refused.encoding().render_depth_fitted(
        &context,
        &at,
        ColorDepth {
            color: &color,
            depth: &depth,
        },
        HostFrame {
            source_frame: Some(next_frame),
            same_frame_capture: capture,
            terms: &[],
        },
        &mut shadow,
    );
    assert!(
        matches!(result, Err(ShadowError::Schedule(MeshAlphaNotConfigured))),
        "{result:?}"
    );
    assert_eq!(
        (
            shadow.last_depth_fit(),
            shadow.depth_fitting_settings(),
            shadow.scene_mut().has_offscreen(),
            context.submission().submitted_serial()
        ),
        (Some(fit), Some(settings), true, before),
        "a refused frame neither changes the fit nor consumes or submits work"
    );
}

#[test]
fn ssr_blend_configured_shadowed_refusal_does_not_take_offscreen() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let (_, mut frame) = renderers(&context);
    let scene = super::super::fitted_shadows::source(true, true, true);
    let mut shadow = super::super::fitted_shadows::fitted_scene(&context, &scene);
    let _arena = queue_offscreen(&context, &mut frame, &mut shadow);
    let [color, depth] = configured_attachments(&frame);
    let mut encoder = context.submission().begin(context.device()).unwrap();
    let result = frame.encoding().encode_shadowed(
        &context,
        &view(overhead_pose(), TARGET),
        ColorDepth {
            color: &color,
            depth: &depth,
        },
        &mut encoder,
        &mut shadow,
    );
    encoder.finish().cancel();
    assert!(
        matches!(result, Err(ShadowError::Schedule(MeshAlphaNotConfigured))),
        "{result:?}"
    );
    assert!(shadow.scene_mut().has_offscreen());
}

fn renderers(context: &GpuContext) -> (ConfiguredFrameRenderer, ConfiguredFrameRenderer) {
    let (opaque, _) = at_opaque_budget(context);
    let mut configuration = opaque.configuration().clone();
    configuration.mesh_alpha = true;
    let allowed = ConfiguredFrameRenderer::new(
        context,
        configuration.clone(),
        AllocationBudget(u64::MAX / 2),
    )
    .unwrap();
    configuration.mesh_alpha = false;
    let refused =
        ConfiguredFrameRenderer::new(context, configuration, AllocationBudget(u64::MAX / 2))
            .unwrap();
    (allowed, refused)
}

fn queue_offscreen(
    context: &GpuContext,
    renderer: &mut ConfiguredFrameRenderer,
    shadow: &mut ShadowedScene,
) -> ProgramArena {
    const BYTES: u64 = 1 << 20;
    let mut runtime = ProgramRuntime::new(
        context.device().clone(),
        context.submission().clone(),
        AllocationBudget(BYTES),
    );
    let reservation = renderer
        .reserve(context, ProgramRuntime::arena_allocations(BYTES), None)
        .unwrap();
    let arena = runtime.open_arena(reservation).unwrap();
    let packet = OffscreenState::new(&runtime)
        .build(&mut runtime, &arena, &OffscreenFrame::default())
        .unwrap();
    let recording = context.submission().begin(context.device()).unwrap();
    shadow
        .scene_mut()
        .offer_program_entries(packet.admit(&recording).unwrap());
    recording.finish().cancel();
    assert!(shadow.scene_mut().has_offscreen());
    arena
}
