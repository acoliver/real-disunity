use super::*;
use crate::FrameProfile;
use worldrunner_render_gpu::configuration::ConfigurationError;
use worldrunner_render_scene::device::GpuContext;

const SIZE: Viewport = Viewport {
    width: 8,
    height: 8,
};
const NEXT: Viewport = Viewport {
    width: 16,
    height: 8,
};

fn options() -> crate::ViewerOptions {
    crate::ViewerOptions {
        frame_profile: FrameProfile::Hdr {
            samples: 1,
            tone_map: crate::ToneMap::Reinhard,
        },
        ..crate::tests::options()
    }
}

fn rcas() -> crate::NativeRcasSettings {
    crate::NativeRcasSettings {
        stops: 0.5,
        domain: crate::RcasDomain::EncodedOutput,
    }
}

fn presentation(context: &GpuContext, options: &crate::ViewerOptions) -> Presentation {
    Presentation::new(
        context,
        COLOR,
        [SIZE, SIZE],
        options.frame_profile,
        None,
        &PresentationPolicy {
            presentation_cap_bytes: None,
            game: crate::GameRendering::default(),
            receiver_gradients:
                worldrunner_render_scene::compositor::ReceiverGradientReservation::Opposing,
            capture_pool: crate::CapturePoolPolicy::default(),
            recipes: true,
        },
    )
    .unwrap()
}

fn collect(context: &GpuContext, presentation: &mut Presentation) {
    context.submission().wait_submitted().unwrap();
    context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
    presentation.scheduler.collect();
    assert_eq!(
        context.submission().submitted_serial(),
        context.submission().completed_serial()
    );
}

fn replace_profile(
    context: &GpuContext,
    presentation: &mut Presentation,
    options: &crate::ViewerOptions,
) {
    let (mut settings, _) = setup::configuration(
        context.device().features(),
        COLOR,
        SIZE,
        options.frame_profile,
        None,
    )
    .unwrap();
    settings.additional = planning::additional(SIZE, Some(256 * 1024 * 1024));
    let census = context.submission().census();
    let before = census
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget);
    presentation
        .scheduler
        .reconfigure(context, settings)
        .unwrap();
    let after = census
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget);
    assert!(
        after > before,
        "replacement targets were not counted by the census"
    );
}

#[test]
fn post_enable_disable_and_collected_replacement_match_live_residency() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = pollster::block_on(GpuContext::request_for_test()).unwrap();
    let mut options = options();
    let mut presentation = presentation(&context, &options);
    assert!(
        context
            .submission()
            .census()
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget)
            > 0,
        "initial presentation targets were not counted by the census"
    );
    context
        .submission()
        .begin(context.device())
        .unwrap()
        .finish()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    assert!(context.submission().submitted_serial() > context.submission().completed_serial());
    options.frame_profile = FrameProfile::HdrNativeRcas {
        samples: 1,
        tone_map: crate::ToneMap::Reinhard,
        rcas: rcas(),
    };
    replace_profile(&context, &mut presentation, &options);
    assert!(presentation.scheduler.has_effect_history());
    assert!(context.submission().submitted_serial() > context.submission().completed_serial());
    options.frame_profile = self::options().frame_profile;
    replace_profile(&context, &mut presentation, &options);
    assert!(!presentation.scheduler.configuration().post.enabled());
    collect(&context, &mut presentation);
    assert_later_replacement(&context, &mut presentation);
}

fn assert_later_replacement(context: &GpuContext, presentation: &mut Presentation) {
    let census = context.submission().census();
    let before = census
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget);
    presentation.resize(context, NEXT, NEXT).unwrap();
    let after = census
        .snapshot()
        .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget);
    assert!(
        after > before,
        "replacement targets were not counted by the census"
    );
}

fn recipe() -> crate::RetainedCaptureRecipe {
    crate::RetainedCaptureRecipe::new(
        1,
        2,
        crate::CaptureJitter::None,
        false,
        vec![crate::CaptureOutput::Srgb8],
        1024 * 1024,
    )
    .unwrap()
    .with_native_rcas(rcas())
    .unwrap()
}

fn restore_recipe(context: &GpuContext, presentation: &mut Presentation) {
    let recipe = recipe();
    presentation
        .resize_recipe(context, SIZE, recipe.native_rcas())
        .unwrap();
    assert!(presentation.scheduler.has_effect_history());
    assert!(
        context
            .submission()
            .census()
            .snapshot()
            .get(worldrunner_render_gpu::census::ResourceClass::RenderTarget)
            > 0,
        "recipe targets were not counted by the census"
    );
    collect(context, presentation);
    presentation.resize(context, SIZE, SIZE).unwrap();
    assert!(!presentation.scheduler.configuration().post.enabled());
    collect(context, presentation);
}

#[test]
fn restored_recipe_history_matches_planned_replacement_peak() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let options = options();
    let mut presentation = presentation(&context, &options);
    restore_recipe(&context, &mut presentation);
    assert_later_replacement(&context, &mut presentation);
}

#[test]
fn retained_history_replacement_above_census_capacity_refuses_without_publication() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context = GpuContext::shared_for_test().unwrap();
    let options = options();
    let large = Viewport {
        width: 32,
        height: 8,
    };
    let mut presentation = presentation(&context, &options);
    restore_recipe(&context, &mut presentation);
    let census = context.submission().census().clone();
    let cap = u64::try_from(census.snapshot().total()).unwrap();
    census.set_capacity(cap);
    let before = presentation.scheduler.generation();
    let texture = presentation.scheduler.targets().texture().clone();
    let result = presentation.resize(&context, large, large);
    assert!(
        matches!(&result,
            Err(ViewerError::Configuration(ConfigurationError::Memory(refusal)))
            if refusal.bytes > refusal.free && refusal.free <= cap),
        "resize was not a census refusal: {result:?}"
    );
    assert_eq!(presentation.scheduler.generation(), before);
    assert_eq!(presentation.scheduler.targets().texture(), &texture);
    assert!(presentation.scheduler.has_effect_history());
}
