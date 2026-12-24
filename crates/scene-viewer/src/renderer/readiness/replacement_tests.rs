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
    assert_eq!(replacement_beside(&settings, &limits), generation);
}
