//! The deferred route draws into single-sample G-buffer targets, so a multisampled scene with a
//! route is refused by name before any pass is recorded; the same scene without a route draws.
use super::declared_casters::{declared_scene, programs};
use super::deferred_gbuffer::route;
use super::fixture::view;
use super::*;
use crate::compositor::{ConfiguredFrameRenderer, RendererConfiguration};
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_post::{AttachmentView, FrameConfig, FrameError, ResourceRef};

const SIZE: u32 = 32;

/// Encodes one frame of the declared scene at `samples` with `route`, and returns the result.
fn encode(samples: u32, route: Option<crate::draw::DeferredRoute>) -> Result<(), FrameError> {
    let context = context();
    let device = context.device();
    let format = OffscreenTarget::SCENE_FORMAT;
    let mut settings = RendererConfiguration::new(
        [SIZE; 2],
        wgpu::TextureFormat::Rgba8UnormSrgb,
        worldrunner_render_post::ToneMap::Clamp,
    );
    settings.frame = FrameConfig::new([SIZE; 2], format, samples);
    let mut renderer =
        ConfiguredFrameRenderer::new(&context, settings, AllocationBudget(1 << 26)).unwrap();
    let pipelines = crate::renderer::ScenePipelines::new(
        device,
        crate::renderer::ScenePipelineOptions::new(format, samples),
    )
    .unwrap();
    let scene = declared_scene();
    let mut gpu =
        crate::test_support::upload_scene(device, context.submission(), &scene, &pipelines)
            .unwrap();
    gpu.set_game_material_programs(&programs(0)).unwrap();
    gpu.set_deferred_route(route);
    let frame = crate::frame::FrameUniform::new(&view(), scene.effects()).unwrap();
    let targets = renderer.targets();
    let color =
        AttachmentView::new(ResourceRef::new("scene color"), targets.scene().texture()).unwrap();
    let depth =
        AttachmentView::new(ResourceRef::new("scene depth"), targets.depth().texture()).unwrap();
    let mut encoder = context.submission().begin(device).unwrap();
    renderer.encoding().encode_scene(
        device,
        &mut encoder,
        crate::compositor::PrefixScene {
            gpu: &mut gpu,
            pipelines: &pipelines,
        },
        crate::compositor::ColorDepth {
            color: &color,
            depth: &depth,
        },
        frame,
    )
}

#[test]
fn a_multisampled_scene_with_a_deferred_route_is_refused_by_name() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let refused = encode(4, Some(route()));
    assert!(
        matches!(
            &refused,
            Err(FrameError::FeaturePreparation { feature, reason })
                if *feature == "deferred G-buffer"
                    && reason == "multisampled scenes are not supported by the deferred route"
        ),
        "expected the deferred route to refuse 4x, got {refused:?}"
    );
    encode(4, None).expect("a multisampled scene without a route draws");
    encode(1, Some(route())).expect("a single-sample scene with a route draws");
    let shared = encode(4, Some(route().with_frame_depth()));
    assert!(
        matches!(
            shared,
            Err(FrameError::FeaturePreparation { reason, .. })
                if reason == "multisampled scenes are not supported by the deferred route"
        ),
        "shared route must preserve the existing 4x refusal"
    );
    let no_prepass = encode(1, Some(route().with_frame_depth()));
    assert!(
        matches!(no_prepass, Err(FrameError::MissingPass(_))),
        "a shared route without checked prepass depth must be refused"
    );
}
