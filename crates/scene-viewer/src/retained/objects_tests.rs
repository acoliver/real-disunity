use super::*;
use crate::RetainedUpdate;
use std::time::Duration;
use worldrunner_render_plan::{
    MaterialHandle, MeshHandle, SceneObject, SceneRotation, SceneTransform,
};

fn host() -> RetainedHost {
    RetainedHost::with_preparation_limit(
        crate::renderer::retained_tests::source(),
        crate::tests::options(),
        64,
    )
    .unwrap()
}

fn object_at(x: i64) -> SceneObject {
    SceneObject::new(
        SceneTransform {
            position_millimeters: [x, 0, 0],
            rotation: SceneRotation::IDENTITY,
            scale_millionths: 1_000_000,
        },
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    )
}

fn add(id: u64, x: i64) -> SceneObjectEdit {
    SceneObjectEdit::Add {
        id: ObjectId(id),
        object: object_at(x),
    }
}

fn table(host: &RetainedHost) -> Vec<SceneObject> {
    host.objects().map(|(_, object)| object).collect()
}

#[test]
fn object_edits_leave_the_materialized_objects_until_they_are_needed() {
    let mut host = host();
    let before = host.scene().clone();
    host.apply(RetainedUpdate::Objects(vec![add(5, 50), add(6, 60)]))
        .unwrap();
    host.apply(RetainedUpdate::Remove(ObjectId(5))).unwrap();
    assert_eq!(host.scene(), &before);
    host.materialize_objects().unwrap();
    assert_eq!(host.scene().geometry().objects(), table(&host).as_slice());
    assert_eq!(host.scene().resources(), before.resources());
    assert_eq!(host.scene().effects(), before.effects());
    let materialized = host.scene().clone();
    host.materialize_objects().unwrap();
    assert_eq!(host.scene(), &materialized);
}

#[test]
fn a_batch_may_remove_and_add_back_an_id_it_touches() {
    let mut host = host();
    host.apply(RetainedUpdate::Objects(vec![
        add(5, 50),
        SceneObjectEdit::Remove(ObjectId(5)),
        add(5, 51),
        SceneObjectEdit::Remove(ObjectId(0)),
        add(0, 1),
    ]))
    .unwrap();
    assert_eq!(
        host.object(ObjectId(5))
            .unwrap()
            .transform()
            .position_millimeters[0],
        51
    );
    assert_eq!(
        host.object(ObjectId(0))
            .unwrap()
            .transform()
            .position_millimeters[0],
        1
    );
}

#[test]
fn a_batch_rejects_edits_that_depend_on_its_own_removals() {
    let mut host = host();
    let before: Vec<_> = host.objects().collect();
    for (edits, message) in [
        (
            vec![
                SceneObjectEdit::Remove(ObjectId(0)),
                SceneObjectEdit::Remove(ObjectId(0)),
            ],
            "object edit 1: driver failed: unknown object ID",
        ),
        (
            vec![
                SceneObjectEdit::Remove(ObjectId(0)),
                SceneObjectEdit::Replace {
                    id: ObjectId(0),
                    object: object_at(3),
                },
            ],
            "object edit 1: driver failed: unknown object ID",
        ),
        (
            vec![add(5, 50), add(6, 60), add(5, 52)],
            "object edit 2: driver failed: duplicate object ID",
        ),
    ] {
        let error = host.apply(RetainedUpdate::Objects(edits)).unwrap_err();
        assert!(
            matches!(&error, ViewerError::Driver(text) if text == message),
            "{error:?}"
        );
        assert_eq!(host.objects().collect::<Vec<_>>(), before);
    }
}

#[test]
fn a_rebuild_after_object_edits_prepares_the_edited_objects() {
    let mut host = host();
    host.apply(RetainedUpdate::Objects(vec![
        add(5, 50),
        SceneObjectEdit::Replace {
            id: ObjectId(0),
            object: object_at(7),
        },
    ]))
    .unwrap();
    host.apply(RetainedUpdate::Resources {
        resources: host.scene().resources().clone(),
        meshes: host.scene().geometry().meshes().to_vec(),
    })
    .unwrap();
    let preparation = host.readiness.queue.back().unwrap();
    let ids: Vec<_> = host.objects().map(|(id, _)| id).collect();
    assert_eq!(preparation.ids, ids);
    let prepared = preparation
        .scene
        .as_ref()
        .unwrap()
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert_eq!(
        prepared.scene().geometry().objects(),
        table(&host).as_slice()
    );
    assert_eq!(prepared.scene(), host.scene());
}

#[test]
fn terrain_replacement_after_object_edits_keeps_the_edited_objects() {
    let mut host = host();
    host.apply(RetainedUpdate::Objects(vec![add(5, 50)]))
        .unwrap();
    host.apply(RetainedUpdate::Terrain(None)).unwrap();
    assert_eq!(host.scene().geometry().objects(), table(&host).as_slice());
}

#[test]
fn supplier_rejects_in_place_object_edits_before_startup() {
    let mut host = RetainedHost::with_initial_content(crate::tests::options(), |_| {
        panic!("edits must not resolve initial content")
    })
    .unwrap();
    for update in [
        RetainedUpdate::Add {
            id: ObjectId(1),
            object: object_at(1),
        },
        RetainedUpdate::Replace {
            id: ObjectId(0),
            object: object_at(2),
        },
        RetainedUpdate::Remove(ObjectId(0)),
        RetainedUpdate::Objects(vec![add(1, 3)]),
    ] {
        assert!(matches!(
            host.apply(update),
            Err(ViewerError::InitialSceneUnavailable)
        ));
        assert_eq!(host.objects().count(), 0);
        assert_eq!(host.accepted_generation(), 0);
        assert_eq!(host.preparations_in_flight(), 0);
        assert!(!host.objects_stale);
        assert!(host.scene.is_none());
    }
}
