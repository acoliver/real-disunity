//! A scene that carries a contour style table reserves the contour ID targets, so frames with
//! outlined objects are drawn instead of refused, for the first scene and for replacements.
use super::*;
use crate::{RetainedEvent, RetainedHost, RetainedUpdate, SceneContent};
use std::time::{Duration, Instant};
use worldrunner_render_plan::{SceneContourStyle, SceneContours};

fn contour_effects() -> SceneEffects {
    let mut styles = vec![None; 256];
    styles[1] = Some(SceneContourStyle::default());
    crate::tests::scene(false)
        .effects()
        .unwrap()
        .clone()
        .with_contours(SceneContours::new([1920, 1080], styles).unwrap())
        .unwrap()
}

/// The viewer fixture scene with a style table and its one object outlined with ID 1.
pub(crate) fn contour_source() -> RenderScene {
    let base = source();
    let outlined = base.geometry().objects()[0].with_contour_id(1);
    base.with_objects_and_effects(vec![outlined], Some(contour_effects()))
        .unwrap()
}

fn options() -> crate::ViewerOptions {
    crate::ViewerOptions {
        size: [64, 64],
        ..crate::tests::options()
    }
}

fn configuration() -> worldrunner_render_scene::compositor::RendererConfiguration {
    worldrunner_render_scene::compositor::RendererConfiguration::new(
        [64, 64],
        COLOR,
        worldrunner_render_post::ToneMap::Clamp,
    )
}

#[test]
fn effects_reserve_contour_ids_exactly_when_the_table_defines_styles() {
    let plain = source();
    let plain = plain.effects().unwrap();
    assert!(!plain.contours().defines_styles());
    let settings = super::super::retained::effects_configuration(configuration(), plain).unwrap();
    assert!(!settings.contour_ids);

    let contour = contour_effects();
    let settings =
        super::super::retained::effects_configuration(configuration(), &contour).unwrap();
    assert!(settings.contour_ids);

    let cleared = super::super::retained::effects_configuration(settings, plain).unwrap();
    assert!(
        !cleared.contour_ids,
        "a replacement without styles releases the reservation"
    );
}

#[test]
fn a_first_scene_with_outlined_objects_is_drawn() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut host = RetainedHost::new(contour_source(), options()).unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    assert!(renderer.presentation.scheduler.configuration().contour_ids);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
}

#[test]
fn a_replacement_scene_with_outlined_objects_is_drawn() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut host = RetainedHost::new(source(), options()).unwrap();
    let mut renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
    assert!(!renderer.presentation.scheduler.configuration().contour_ids);
    host.apply(RetainedUpdate::ReplaceScene(Box::new(SceneContent {
        scene: contour_source(),
        camera: crate::tests::START_CAMERA,
        game: crate::GameRendering::default(),
        settings: None,
    })))
    .unwrap();
    let generation = host.accepted_generation();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        renderer.publish_retained(&mut host.render).unwrap();
        if let Some(event) = host.take_replacement_event() {
            assert_eq!(
                event,
                RetainedEvent::SceneReplacement {
                    generation,
                    outcome: crate::SceneReplacementOutcome::Published,
                }
            );
            break;
        }
        assert!(Instant::now() < deadline, "replacement did not resolve");
        std::thread::yield_now();
    }
    assert!(renderer.presentation.scheduler.configuration().contour_ids);
    assert!(renderer.render_retained(&mut host).unwrap().is_some());
    renderer.drain().unwrap();
}
