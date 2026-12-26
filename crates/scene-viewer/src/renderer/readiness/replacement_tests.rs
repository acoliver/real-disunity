//! A scene replacement counts, beside its scene, the renderer generation built while the live
//! one still holds its storage.
use super::replacement_beside;
use std::sync::Arc;
use worldrunner_render_post::{FrameError, FrameFeature};
use worldrunner_render_scene::compositor::{
    GameBuild, GameFeatureFactory, GamePasses, RendererConfiguration, TargetDeclaration,
    TargetExtent,
};
use worldrunner_render_scene::draw::DeferredRoute;

#[test]
fn replacement_tier_estimate_counts_gpu_bytes_not_capture_host_storage() {
    use crate::renderer::texture_tiers::tests::{prepared, tiers};
    use worldrunner_render_gpu::configuration::ConfigurationError;

    let limits = wgpu::Limits::default();
    let capture = worldrunner_render_scene::Viewport {
        width: 64,
        height: 64,
    };
    let pool = 8 * 1024 * 1024;
    for recipes in [false, true] {
        // 12 bytes per pixel for attachments and three four-byte GPU readbacks.
        let gpu = 64 * 64 * (12 + 3 * 4);
        let full = gpu + 65_536 + if recipes { pool } else { 0 };
        let inventory = |cap| {
            let policy = crate::presentation::PresentationPolicy {
                recipes,
                presentation_cap_bytes: Some(cap),
                capture_pool: crate::CapturePoolPolicy::Fixed(pool),
                receiver_gradients: crate::presentation::receiver_reservation(None),
                game: crate::GameRendering::default(),
            };
            let settings = RendererConfiguration::new(
                [64, 64],
                wgpu::TextureFormat::Rgba8UnormSrgb,
                worldrunner_render_post::ToneMap::Clamp,
            );
            policy.inventory(settings, capture, &limits, None)
        };
        assert!(matches!(
            inventory(full - 1),
            Err(crate::ViewerError::Configuration(ConfigurationError::Budget { required, budget }))
                if required == full && budget == full - 1
        ));
        let (settings, _) = inventory(full).unwrap();
        let beside = replacement_beside(&settings, None, &limits);
        assert_eq!(beside, gpu);

        // The chooser adds the fixed 21,844-byte chain beside the reducible one.
        for (capacity, drops, kept) in [(141_992, 0, 21_844), (141_991, 1, 5_460)] {
            let census = worldrunner_render_gpu::census::MemoryCensus::new();
            census.set_capacity(capacity);
            let choice = tiers()
                .apply_to_census(&mut prepared(&[0]), &census, beside)
                .unwrap();
            assert!(choice.fits);
            assert_eq!(choice.other_bytes, 120_148);
            assert_eq!(choice.authored_bytes, 21_844);
            assert_eq!((choice.dropped_levels, choice.kept_bytes), (drops, kept));
        }
    }
}

#[test]
fn a_superseded_candidate_registration_does_not_match_the_next_front() {
    assert!(!super::super::registration_matches(7, Some(8)));
    assert!(!super::super::registration_matches(7, None));
    assert!(super::super::registration_matches(8, Some(8)));
}

struct FrameTarget;

impl GameFeatureFactory for FrameTarget {
    fn name(&self) -> &'static str {
        "replacement route target"
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(
            "borrowed replacement target",
            wgpu::TextureFormat::Rgba8Unorm,
            TargetExtent::Frame,
        )]
    }

    fn build(&self, _: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(crate::presentation::game_tests::Nothing))
    }
}

#[test]
fn a_replacement_counts_the_generation_it_builds() {
    let limits = wgpu::Limits::default();
    let settings = RendererConfiguration::new(
        [1920, 1080],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    let generation = settings.allocations().validate(&limits).unwrap();
    assert!(
        generation >= 1920 * 1080 * 4,
        "the frame targets are counted"
    );
    assert_eq!(replacement_beside(&settings, None, &limits), generation);
}

#[test]
fn a_replacement_excludes_a_game_target_borrowed_from_its_route() {
    let limits = wgpu::Limits::default();
    let mut settings = RendererConfiguration::new(
        [1920, 1080],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    let name = "borrowed replacement target";
    let format = wgpu::TextureFormat::Rgba8Unorm;
    settings.game_passes = GamePasses::new().with(Arc::new(FrameTarget));
    let (slot, route) = DeferredRoute::new(vec![(name, format)]).shared_slot();
    let _slot = slot;
    let with_route = replacement_beside(&settings, Some(&route), &limits);
    let without_route = replacement_beside(&settings, None, &limits);
    assert_eq!(without_route - with_route, 1920 * 1080 * 4);
}

#[test]
fn renderer_configuration_validation_uses_route_depth_declarations() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let context =
        crate::renderer::GpuContext::shared_for_test_with_features(wgpu::Features::empty())
            .expect("replacement validation needs a GPU context");
    let mut settings = RendererConfiguration::new(
        [32, 32],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    settings.game_passes = GamePasses::new().with(Arc::new(RouteDepthTarget));
    let (_, route) = DeferredRoute::new(vec![(
        "replacement colour",
        wgpu::TextureFormat::Rgba8Unorm,
    )])
    .with_depth_target("replacement depth")
    .shared_slot();

    assert!(settings.validate(&context, Some(&route)).is_ok());
    assert!(settings.validate(&context, None).is_err());
}

struct RouteDepthTarget;

impl GameFeatureFactory for RouteDepthTarget {
    fn name(&self) -> &'static str {
        "replacement route depth target"
    }

    fn targets(&self, _frame: &worldrunner_render_post::FrameConfig) -> Vec<TargetDeclaration> {
        vec![TargetDeclaration::new(
            "replacement depth",
            wgpu::TextureFormat::Depth32Float,
            TargetExtent::Frame,
        )]
    }

    fn build(&self, _: &GameBuild<'_>) -> Result<Box<dyn FrameFeature>, FrameError> {
        Ok(Box::new(crate::presentation::game_tests::Nothing))
    }
}

#[test]
fn replacement_tier_counts_readback_but_leaves_the_live_timer_in_the_census() {
    let limits = wgpu::Limits::default();
    let mut settings = RendererConfiguration::new(
        [8, 8],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    settings.additional.readback("staging", [16, 16], 4, 3);
    let generation = settings.allocations().gpu_bytes(&limits).unwrap();
    assert_eq!(generation, 8 * 8 * 12 + 3 * 256 * 16);
    assert_eq!(replacement_beside(&settings, None, &limits), generation);

    // Startup includes the timestamp ring. Replacing a scene keeps the same ring.
    settings.timing = worldrunner_render_post::TimingMode::Required;
    let ring = worldrunner_render_post::allocation::timing_allocations()
        .gpu_bytes(&limits)
        .unwrap();
    assert!(ring > 0);
    let full = settings.allocations_with_route(None).unwrap();
    assert_eq!(full.gpu_bytes(&limits), Ok(generation + ring));
    assert_eq!(replacement_beside(&settings, None, &limits), generation);
}
