use super::*;
use worldrunner_render_plan::{SceneAlphaMode, SceneBlend, SceneBlendKind, SceneSsr};

fn blended_reflection_scene() -> RenderScene {
    let effects = fixture::effects()
        .with_ssr(SceneSsr {
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    let blend = SceneBlend {
        depth_write: true,
        ..SceneBlend::new(SceneBlendKind::Straight)
    };
    fixture::scene_with(effects, SceneAlphaMode::Blend(blend))
}

#[test]
fn gpu_public_split_capture_completes_the_first_blended_reflection_frame() {
    let _session = worldrunner_render_scene::test_support::SceneTestSession::acquire();
    let mut frame = Frame::from_scene(&blended_reflection_scene());
    assert!(frame.gpu.uses_stock_mesh_alpha());
    assert_eq!(frame.gpu.statistics().passes, PassDrawStatistics::default());
    let seen = Arc::new(parking_lot::RwLock::new(Seen::default()));
    let mut sampler = frame.sampler(&seen);

    frame.settle();
    let (suffix, observer) = frame.capture_composed(&view(0), &mut sampler);
    assert_eq!(suffix, Ok(()));
    assert_eq!(observer.outcome(), Some(CaptureOutcome::Complete));
    frame.settle();
}
