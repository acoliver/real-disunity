use super::*;
use crate::RetainedUpdate;
use std::time::Duration;
use worldrunner_render_plan::{
    MaterialHandle, MeshHandle, SceneContourStyle, SceneContours, SceneEffects, SceneObject,
    SceneTransform,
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
        SceneTransform::from_uniform_scale([x, 0, 0], 1_000_000),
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
    let preparation = host.preparations_for_test().into_iter().last().unwrap();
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

#[test]
fn refusing_alpha_disable_leaves_stale_objects_unmaterialized() {
    use crate::renderer::retained_tests::resource_budget::reflection_source_with_unused_blend;
    use worldrunner_render_post::FrameError::MeshAlphaNotConfigured;

    let scene = reflection_source_with_unused_blend();
    let effects = scene.effects().unwrap().clone().with_mesh_alpha(true);
    let scene = scene
        .with_objects_and_effects(scene.geometry().objects().to_vec(), Some(effects.clone()))
        .unwrap();
    let mut host = RetainedHost::new(scene, crate::tests::options()).unwrap();
    host.apply(RetainedUpdate::Add {
        id: ObjectId(123),
        object: SceneObject::new(
            SceneTransform::IDENTITY,
            MeshHandle::from_raw(0),
            MaterialHandle::from_raw(1),
        ),
    })
    .unwrap();
    let before = (
        host.scene().clone(),
        host.objects().collect::<Vec<_>>(),
        host.accepted_generation(),
        host.ready_generation(),
        host.preparations_in_flight(),
    );
    assert!(host.objects_stale);
    assert!(matches!(
        host.apply(RetainedUpdate::Settings(Box::new(
            effects.with_mesh_alpha(false)
        ))),
        Err(ViewerError::Schedule(MeshAlphaNotConfigured))
    ));
    assert!(host.objects_stale);
    assert_eq!(
        (
            host.scene().clone(),
            host.objects().collect::<Vec<_>>(),
            host.accepted_generation(),
            host.ready_generation(),
            host.preparations_in_flight()
        ),
        before
    );
}

#[test]
fn refusing_blended_resources_leaves_stale_objects_unmaterialized() {
    use crate::renderer::retained_tests::resource_budget::reflection_source_with_unused_blend;
    use worldrunner_render_plan::SceneResources;
    use worldrunner_render_post::FrameError::MeshAlphaNotConfigured;

    let mut host = host();
    host.apply(RetainedUpdate::Objects(vec![add(5, 50)]))
        .unwrap();
    let before = (
        host.objects_stale,
        host.scene().clone(),
        host.objects().collect::<Vec<_>>(),
        host.accepted_generation(),
        host.ready_generation(),
        host.preparations_in_flight(),
    );
    assert!(before.0);
    let blend = reflection_source_with_unused_blend()
        .resources()
        .materials()[1];
    let error = host
        .apply(RetainedUpdate::Resources {
            resources: SceneResources::new(
                host.scene().resources().textures().to_vec(),
                vec![blend],
            )
            .unwrap(),
            meshes: host.scene().geometry().meshes().to_vec(),
        })
        .unwrap_err();
    assert!(matches!(
        error,
        ViewerError::Schedule(MeshAlphaNotConfigured)
    ));
    assert_eq!(
        (host.objects_stale, host.scene() == &before.1),
        (true, true),
        "refusal must preserve both the stale flag and the cached scene"
    );
    assert_eq!(host.objects().collect::<Vec<_>>(), before.2);
    assert_eq!(host.accepted_generation(), before.3);
    assert_eq!(host.ready_generation(), before.4);
    assert_eq!(host.preparations_in_flight(), before.5);
}

fn styled(host: &RetainedHost, defined: &[u8]) -> Box<SceneEffects> {
    let mut styles = vec![None; 256];
    for &id in defined {
        styles[usize::from(id)] = Some(SceneContourStyle::default());
    }
    Box::new(
        host.scene()
            .effects()
            .unwrap()
            .clone()
            .with_contours(SceneContours::new([1920, 1080], styles).unwrap())
            .unwrap(),
    )
}

fn member_edits(id: u8) -> [RetainedUpdate; 3] {
    let member = object_at(1).with_contour_id(id);
    [
        RetainedUpdate::Add {
            id: ObjectId(5),
            object: member,
        },
        RetainedUpdate::Replace {
            id: ObjectId(0),
            object: member,
        },
        RetainedUpdate::Objects(vec![SceneObjectEdit::Add {
            id: ObjectId(5),
            object: member,
        }]),
    ]
}

fn accepted(host: &RetainedHost) -> (Vec<(ObjectId, SceneObject)>, u64, usize, bool) {
    (
        host.objects().collect(),
        host.accepted_generation(),
        host.preparations_in_flight(),
        host.objects_stale,
    )
}

#[test]
fn contour_member_edits_require_an_accepted_style() {
    let mut host = host();
    let before = accepted(&host);
    for edit in member_edits(1) {
        assert!(host.apply(edit).is_err());
        assert_eq!(accepted(&host), before);
    }

    host.apply(RetainedUpdate::Settings(styled(&host, &[1])))
        .unwrap();
    for edit in member_edits(2) {
        assert!(host.apply(edit).is_err());
    }
    assert_eq!(host.accepted_generation(), before.1 + 1);
    for edit in member_edits(1) {
        let mut accepting = host_with_styles();
        accepting.apply(edit).unwrap();
        assert_eq!(accepting.preparations_in_flight(), 2);
    }

    host.apply(RetainedUpdate::Replace {
        id: ObjectId(0),
        object: object_at(1).with_contour_id(1),
    })
    .unwrap();
    let live = accepted(&host);
    let effects = host.scene().effects().cloned();
    assert!(
        host.apply(RetainedUpdate::Settings(styled(&host, &[])))
            .is_err()
    );
    assert_eq!(accepted(&host), live);
    assert_eq!(host.scene().effects().cloned(), effects);

    host.apply(RetainedUpdate::Replace {
        id: ObjectId(0),
        object: object_at(1),
    })
    .unwrap();
    host.apply(RetainedUpdate::Settings(styled(&host, &[])))
        .unwrap();
}

fn host_with_styles() -> RetainedHost {
    let mut host = host();
    host.apply(RetainedUpdate::Settings(styled(&host, &[1])))
        .unwrap();
    host
}

#[test]
fn hidden_objects_stay_hidden_through_replace_and_id_reuse() {
    let mut host = host();
    let id = ObjectId(0);
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id,
        visible: false,
    }]))
    .unwrap();
    assert_eq!(host.visible.get(&id), Some(&false));

    let replacement = object_at(1);
    host.apply(RetainedUpdate::Replace {
        id,
        object: replacement,
    })
    .unwrap();
    assert_eq!(host.visible.get(&id), Some(&false));

    host.apply(RetainedUpdate::Objects(vec![
        SceneObjectEdit::Remove(id),
        SceneObjectEdit::Add {
            id,
            object: object_at(0),
        },
    ]))
    .unwrap();
    assert_eq!(host.visible.get(&id), None);
    assert_eq!(
        host.staged_preparations.back().unwrap().visibility.get(&id),
        None
    );
}

#[test]
fn queued_object_visibility_is_snapshot_with_its_generation() {
    let mut host = host();
    let id = ObjectId(0);
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id,
        visible: false,
    }]))
    .unwrap();
    assert_eq!(
        host.staged_preparations.back().unwrap().visibility.get(&id),
        Some(&false)
    );
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id,
        visible: true,
    }]))
    .unwrap();
    assert_eq!(
        host.staged_preparations
            .front()
            .unwrap()
            .visibility
            .get(&id),
        Some(&false)
    );
}
