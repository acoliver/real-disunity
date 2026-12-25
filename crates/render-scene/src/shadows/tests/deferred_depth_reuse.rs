//! Deferred lighting keeps its depth copy writable when relief cards read Opaque depth.
use super::deferred_lighting::lit_route;
use super::impostor::{camera, source};
use super::*;
use crate::shadows::ShadowedTarget;

fn deferred_scene() -> RenderScene {
    let base = source(true, [255, 255, 0, 0], false);
    let mut parts = super::fixture::effects_parts(600_000);
    parts.ssao = Some(crate::ssr::neutral_ao());
    let effects = SceneEffects::new(parts).unwrap();
    base.with_objects_and_effects(base.geometry().objects().to_vec(), Some(effects))
        .unwrap()
}

fn frame_renderer(context: &GpuContext, scene: &RenderScene) -> crate::compositor::FrameRenderer {
    crate::compositor::FrameRenderer::hdr(
        context,
        [camera().viewport().width, camera().viewport().height],
        OffscreenTarget::COLOR_FORMAT,
        1,
        worldrunner_render_post::ToneMap::Reinhard,
        scene.effects(),
    )
    .unwrap()
}

fn planned_depths() -> Vec<String> {
    crate::compositor::plan_trace::take()
        .into_iter()
        .flat_map(|plan| plan.passes)
        .filter(|pass| pass.starts_with("Opaque#") || pass.starts_with("DeferredLighting#"))
        .collect()
}

#[test]
fn deferred_lighting_writes_depth_when_relief_cards_reuse_it() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let view = camera();
    let scene = deferred_scene();
    let mut renderer = ShadowedScene::new(
        &context,
        PreparedScene::new(&scene).unwrap(),
        settings(),
        ShadowedTarget::new(OffscreenTarget::SCENE_FORMAT, 1),
    )
    .unwrap();
    renderer.scene_mut().set_deferred_route(Some(lit_route()));
    renderer
        .set_depth_fitting(
            &context,
            Some(crate::shadows::sdsm::SdsmSettings {
                policy: crate::shadows::sdsm::AdoptionPolicy::SameFrameCapture,
                range: super::sdsm::policy(),
            }),
        )
        .unwrap();
    let mut scheduler = frame_renderer(&context, &scene);
    let (color, depth) = crate::offscreen::scheduler::scene_attachments(&scheduler).unwrap();
    let mut target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    scheduler
        .prepare_receiver_gradients(context.device(), renderer.scene_mut(), 0.0)
        .unwrap();
    renderer
        .render_depth_fitted_host(
            &context,
            &view,
            crate::compositor::ColorDepth {
                color: &color,
                depth: &depth,
            },
            crate::shadows::sdsm::HostFrame {
                source_frame: None,
                same_frame_capture: true,
                terms: &[],
            },
            &mut scheduler,
        )
        .unwrap();
    let passes = planned_depths();
    let opaque = passes
        .iter()
        .find(|pass| pass.starts_with("Opaque#"))
        .unwrap();
    let deferred = passes
        .iter()
        .find(|pass| pass.starts_with("DeferredLighting#"))
        .unwrap();
    assert!(
        opaque.contains("!ro"),
        "Opaque depth must be read-only: {opaque}"
    );
    assert!(
        !deferred.contains("!ro"),
        "deferred depth must be writable: {deferred}"
    );
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            scheduler
                .encode_output(encoder, target.color_view())
                .unwrap();
            target.encode_readback(encoder).unwrap();
            Ok::<_, std::convert::Infallible>(())
        })
        .unwrap();
    let pixels = target
        .read_encoded(&context, prepared.submit().unwrap().index().unwrap())
        .unwrap();
    assert!(pixels.pixels.chunks_exact(4).any(|pixel| pixel[0] > 8));
}
