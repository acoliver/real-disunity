mod game_edits;
use super::*;
use crate::RetainedEvent;
use std::time::Duration;

fn host(limit: usize) -> RetainedHost {
    RetainedHost::with_preparation_limit(
        crate::renderer::retained_tests::source(),
        crate::tests::options(),
        limit,
    )
    .unwrap()
}

fn camera() -> RetainedUpdate {
    let options = crate::tests::options();
    RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: options.pose,
        lens: options.camera,
    }
}

#[test]
fn pressure_is_typed_and_leaves_all_state_unchanged() {
    let mut host = host(2);
    host.apply(camera()).unwrap();
    host.apply(camera()).unwrap();
    let scene = host.scene().clone();
    for _ in 0..100 {
        assert!(matches!(
            host.apply(camera()),
            Err(ViewerError::BackPressure { limit: 2 })
        ));
    }
    assert_eq!(host.preparations_in_flight(), 2);
    assert_eq!(host.accepted_generation(), 2);
    assert_eq!(host.ready_generation(), 0);
    assert_eq!(host.scene(), &scene);
    assert_eq!(host.preparations_for_test().len(), 2);
}

#[test]
fn generation_order_is_acceptance_order_even_when_later_preparation_finishes_first() {
    let mut host = host(3);
    let update = RetainedUpdate::Resources {
        resources: host.scene().resources().clone(),
        meshes: host.scene().geometry().meshes().to_vec(),
    };
    host.apply(update).unwrap();
    host.apply(camera()).unwrap();
    assert_eq!(host.preparations_for_test()[0].generation, 1);
    assert_eq!(host.preparations_for_test()[1].generation, 2);
    assert!(host.preparations_for_test()[1].scene.is_none());
    let prepared = host.preparations_for_test()[0]
        .scene
        .as_ref()
        .unwrap()
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert_eq!(prepared.scene(), host.scene());
    assert_eq!(host.ready_generation(), 0);
    assert_eq!(host.preparations_in_flight(), 2);
    // Publishing is the renderer's; main's mirror keeps step through the effect it reports.
    host.publish_front();
    host.apply_render_effects();
    assert_eq!(host.ready_generation(), 1);
    host.publish_front();
    host.apply_render_effects();
    assert_eq!(host.ready_generation(), 2);
    assert_eq!(host.preparations_in_flight(), 0);
}

#[test]
fn main_mirror_tracks_the_renderer_queue_through_publication() {
    let mut host = host(3);
    host.apply(camera()).unwrap();
    host.apply(camera()).unwrap();
    assert_eq!(host.queued.len(), 2);
    assert_eq!(host.queued[0].generation, 1);
    assert_eq!(host.queued[1].generation, 2);
    host.publish_front();
    assert_eq!(host.queued.len(), 1);
    assert_eq!(host.queued[0].generation, 2);
    assert!(!host.queued[0].replacement);
    assert_eq!(host.progress().queued, host.preparations_for_test().len());
}

#[test]
fn replacement_tables_allow_new_meshes_materials_and_objects() {
    let mut host = host(4);
    let mut meshes = host.scene().geometry().meshes().to_vec();
    meshes.push(meshes[0].clone());
    let mut materials = host.scene().resources().materials().to_vec();
    materials.push(materials[0]);
    let resources =
        SceneResources::new(host.scene().resources().textures().to_vec(), materials).unwrap();
    host.apply(RetainedUpdate::Resources { resources, meshes })
        .unwrap();
    let original = host.object(ObjectId(0)).unwrap();
    let object = SceneObject::new(
        *original.transform(),
        worldrunner_render_plan::MeshHandle::from_raw(1),
        worldrunner_render_plan::MaterialHandle::from_raw(1),
    );
    host.apply(RetainedUpdate::Add {
        id: ObjectId(10),
        object,
    })
    .unwrap();
    host.apply(RetainedUpdate::Replace {
        id: ObjectId(0),
        object,
    })
    .unwrap();
    assert_eq!(host.object(ObjectId(10)), Some(object));
    assert_eq!(host.accepted_generation(), 3);
}

#[test]
fn zero_preparation_limit_is_rejected() {
    assert!(
        RetainedHost::with_preparation_limit(
            crate::renderer::retained_tests::source(),
            crate::tests::options(),
            0
        )
        .is_err()
    );
}

mod scene_replacement;

#[test]
fn budget_refusal_drops_the_settings_suffix_and_allows_a_fresh_publication() {
    use crate::{
        FirstPresentedDrawableFailure, FirstPresentedDrawableOutcome, RetainedCaptureOutcome,
    };
    use worldrunner_render_gpu::configuration::{
        AllocationBudget, AllocationBudgetPolicy, ConfigurationError,
    };
    use worldrunner_render_plan::SceneSsr;

    for rebuild in [false, true] {
        let mut host = host(6);
        let scene = host.scene().clone();
        let object = host.object(ObjectId(0)).unwrap();
        let effects = scene
            .effects()
            .unwrap()
            .clone()
            .with_ssr(SceneSsr {
                enabled: rebuild,
                ..Default::default()
            })
            .unwrap();
        host.apply(camera()).unwrap();
        host.apply(RetainedUpdate::Settings(Box::new(effects)))
            .unwrap();
        host.apply(RetainedUpdate::Remove(ObjectId(0))).unwrap();
        host.publish_front();
        assert_eq!(host.preparations_for_test()[0].scene.is_some(), rebuild);
        let id = host.request_capture(3).unwrap();
        host.request_first_presented_drawable(2).unwrap();
        let refused = AllocationBudgetPolicy::Fixed(AllocationBudget(268_615_936))
            .resolve(269_247_480)
            .unwrap_err();
        let error = ViewerError::Configuration(refused);
        assert!(host.reject_settings(&error));
        assert!(matches!(
            error,
            ViewerError::Configuration(ConfigurationError::Budget {
                required: 269_247_480,
                budget: 268_615_936
            })
        ));
        assert!(matches!(&host.refused_settings, Some(refused) if refused.generation == 2));
        assert_eq!(host.preparations_in_flight(), 0);
        assert_eq!(host.ready_generation(), 1);
        assert_eq!(host.scene(), &scene);
        assert_eq!(host.object(ObjectId(0)), Some(object));
        assert_eq!(
            host.take_capture_event(),
            Some(RetainedEvent::Capture {
                id,
                generation: 3,
                outcome: RetainedCaptureOutcome::Cancelled,
            })
        );
        assert!(host.take_capture_event().is_none());
        assert_eq!(
            host.drawable_events.pop_front(),
            Some(RetainedEvent::FirstPresentedDrawable {
                generation: 2,
                outcome: FirstPresentedDrawableOutcome::Failed(
                    FirstPresentedDrawableFailure::Superseded
                ),
            })
        );
        assert!(host.request_capture(3).is_err());
        host.apply(RetainedUpdate::Remove(ObjectId(0))).unwrap();
        assert!(!host.reject_settings(&error));
        host.publish_front();
        assert_eq!(host.ready_generation(), 4);
        assert_eq!(host.object(ObjectId(0)), None);
    }
}
