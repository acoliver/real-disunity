use super::*;
use crate::retained::resource_edits::tests::{append, mesh, texture};
use worldrunner_render_plan::{
    MaterialHandle, MeshHandle, SceneTexture, SceneTransform, TextureHandle,
};

fn host() -> RetainedHost {
    RetainedHost::with_preparation_limit(
        crate::renderer::retained_tests::source(),
        crate::tests::options(),
        64,
    )
    .unwrap()
}

fn object_at(x_millimeters: i16) -> SceneObject {
    SceneObject::new(
        SceneTransform::from_uniform_scale([i64::from(x_millimeters), 0, 0], 1_000_000),
        MeshHandle::from_raw(0),
        MaterialHandle::from_raw(0),
    )
}

/// Screen position of the point `x_millimeters` along the scene's X axis, at the origin's depth.
fn pixel(host: &RetainedHost, x_millimeters: i16) -> [f64; 2] {
    let point = host
        .view()
        .unwrap()
        .unwrap()
        .resolved_view()
        .world_to_screen(glam::Vec3::new(f32::from(x_millimeters) / 1000.0, 0.0, 0.0))
        .unwrap();
    [f64::from(point.x), f64::from(point.y)]
}

fn present(host: &mut RetainedHost) {
    let view = *host.view().unwrap().unwrap().resolved_view();
    host.render.present_pick(&view);
    host.apply_render_effects();
}

fn publish_all(host: &mut RetainedHost) {
    while host.progress().queued != 0 {
        host.publish_front();
    }
}

fn hit(host: &RetainedHost, x_millimeters: i16) -> Option<(ObjectId, u64)> {
    host.pick(pixel(host, x_millimeters), |_| true)
        .map(|hit| (hit.hit.object, hit.generation))
}

#[test]
fn each_frame_sees_the_edits_published_up_to_it_and_no_later_ones() {
    let mut host = host();
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 0)));
    assert_eq!(hit(&host, 1500), None);
    for round in 1..=6_u64 {
        let x = if round % 2 == 1 { 1500 } else { 0 };
        let (from, to) = if x == 1500 { (0, 1500) } else { (1500, 0) };
        host.apply(RetainedUpdate::Replace {
            id: ObjectId(0),
            object: object_at(x),
        })
        .unwrap();
        host.publish_front();
        let presented = round - 1;
        assert_eq!(hit(&host, from), Some((ObjectId(0), presented)));
        assert_eq!(hit(&host, to), None);
        present(&mut host);
        assert_eq!(hit(&host, to), Some((ObjectId(0), round)));
        assert_eq!(hit(&host, from), None);
    }
}

#[test]
fn many_published_edits_between_presentations_arrive_as_their_final_state() {
    let mut host = host();
    present(&mut host);
    host.apply(RetainedUpdate::Objects(vec![
        SceneObjectEdit::Add {
            id: ObjectId(5),
            object: object_at(-1500),
        },
        SceneObjectEdit::Add {
            id: ObjectId(6),
            object: object_at(1500),
        },
    ]))
    .unwrap();
    host.apply(RetainedUpdate::Remove(ObjectId(5))).unwrap();
    host.apply(RetainedUpdate::Objects(vec![
        SceneObjectEdit::Add {
            id: ObjectId(5),
            object: object_at(1500),
        },
        SceneObjectEdit::Remove(ObjectId(6)),
        SceneObjectEdit::Remove(ObjectId(0)),
    ]))
    .unwrap();
    publish_all(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 0)));
    assert_eq!(hit(&host, 1500), None);
    present(&mut host);
    assert_eq!(hit(&host, 0), None);
    assert_eq!(hit(&host, -1500), None);
    assert_eq!(hit(&host, 1500), Some((ObjectId(5), 3)));
    host.apply(RetainedUpdate::Remove(ObjectId(5))).unwrap();
    host.apply(RetainedUpdate::Add {
        id: ObjectId(7),
        object: object_at(-1500),
    })
    .unwrap();
    publish_all(&mut host);
    present(&mut host);
    assert_eq!(hit(&host, 1500), None);
    assert_eq!(hit(&host, -1500), Some((ObjectId(7), 5)));
}

#[test]
fn presenting_twice_without_edits_keeps_the_same_objects() {
    let mut host = host();
    host.apply(RetainedUpdate::Replace {
        id: ObjectId(0),
        object: object_at(1500),
    })
    .unwrap();
    publish_all(&mut host);
    present(&mut host);
    present(&mut host);
    assert_eq!(hit(&host, 1500), Some((ObjectId(0), 1)));
    assert_eq!(hit(&host, 0), None);
}

fn add_distant_objects(host: &mut RetainedHost, count: u64) {
    let edits = (0..count)
        .map(|index| SceneObjectEdit::Add {
            id: ObjectId(100 + index),
            object: SceneObject::new(
                SceneTransform::from_uniform_scale(
                    [200_000 + i64::try_from(index).unwrap() * 4000, 0, 0],
                    1_000_000,
                ),
                MeshHandle::from_raw(0),
                MaterialHandle::from_raw(0),
            ),
        })
        .collect();
    host.apply(RetainedUpdate::Objects(edits)).unwrap();
    publish_all(host);
}

#[test]
fn a_miss_on_the_presented_snapshot_does_no_scene_wide_work() {
    let mut host = host();
    add_distant_objects(&mut host, 40);
    present(&mut host);
    let mut consulted = 0;
    let miss = host.pick(pixel(&host, 1500), |_| {
        consulted += 1;
        true
    });
    assert!(miss.is_none());
    assert_eq!(consulted, 0, "a miss consulted the include predicate");
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 1)));
}

#[test]
fn repeated_picks_of_one_presentation_build_the_index_once() {
    let mut host = host();
    assert_eq!(host.picking.index_builds(), 0);
    present(&mut host);
    assert_eq!(
        host.picking.index_builds(),
        0,
        "building is deferred to the first pick"
    );
    for _ in 0..3 {
        assert_eq!(hit(&host, 0), Some((ObjectId(0), 0)));
        assert_eq!(hit(&host, 1500), None);
    }
    assert_eq!(host.picking.index_builds(), 1);
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 0)));
    assert_eq!(
        host.picking.index_builds(),
        1,
        "an unchanged scene and objects keep the index"
    );
}

#[test]
fn an_edit_is_indexed_only_for_the_presentation_that_carries_it() {
    let mut host = host();
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 0)));
    host.apply(RetainedUpdate::Replace {
        id: ObjectId(0),
        object: object_at(1500),
    })
    .unwrap();
    publish_all(&mut host);
    assert_eq!(hit(&host, 1500), None);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 0)));
    assert_eq!(
        host.picking.index_builds(),
        1,
        "a published edit does not rebuild the shown index"
    );
    present(&mut host);
    assert_eq!(hit(&host, 1500), Some((ObjectId(0), 1)));
    assert_eq!(hit(&host, 0), None);
    assert_eq!(host.picking.index_builds(), 2);
}

#[test]
fn an_object_on_an_appended_mesh_is_hit_once_presented() {
    let mut host = host();
    present(&mut host);
    host.apply(RetainedUpdate::AppendResources(append()))
        .unwrap();
    host.apply(RetainedUpdate::Add {
        id: ObjectId(7),
        object: SceneObject::new(
            SceneTransform::from_uniform_scale([1500, 0, 0], 1_000_000),
            MeshHandle::from_raw(1),
            MaterialHandle::from_raw(1),
        ),
    })
    .unwrap();
    publish_all(&mut host);
    assert_eq!(hit(&host, 1500), None);
    present(&mut host);
    assert_eq!(hit(&host, 1500), Some((ObjectId(7), 2)));
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 2)));
}

#[test]
fn a_replaced_mesh_is_hit_in_its_new_shape_once_presented() {
    let mut host = host();
    present(&mut host);
    assert_eq!(hit(&host, 1500), None);
    host.apply(RetainedUpdate::ReplaceMesh {
        handle: MeshHandle::from_raw(0),
        mesh: mesh(2000),
    })
    .unwrap();
    publish_all(&mut host);
    assert_eq!(hit(&host, 1500), None);
    present(&mut host);
    assert_eq!(hit(&host, 1500), Some((ObjectId(0), 1)));
}

#[test]
fn texture_edits_leave_the_other_textures_in_place_while_a_frame_is_presented() {
    let first_texture = |host: &RetainedHost| match &host.scene().resources().textures()[0] {
        SceneTexture::Texels { bytes, .. } => bytes.as_ptr(),
        other => panic!("expected texels, got {other:?}"),
    };
    let mut host = host();
    // The renderer drops the startup copy when it starts.
    host.initial_scene = None;
    present(&mut host);
    let before = first_texture(&host);
    host.apply(RetainedUpdate::AppendResources(append()))
        .unwrap();
    host.apply(RetainedUpdate::ReplaceTexture {
        handle: TextureHandle::from_raw(1),
        texture: texture(9),
    })
    .unwrap();
    assert_eq!(first_texture(&host), before);
}

#[test]
fn visibility_survives_materialization_and_picking_replay() {
    let mut host = host();
    present(&mut host);
    let before = host.object(ObjectId(0)).unwrap();
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: false,
    }]))
    .unwrap();
    assert_eq!(host.object(ObjectId(0)), Some(before));
    host.materialize_objects().unwrap();
    assert_eq!(host.scene().geometry().objects(), [before]);
    publish_all(&mut host);
    assert_eq!(
        host.picking.published_visibility().get(&ObjectId(0)),
        Some(&false)
    );
    present(&mut host);
    assert_eq!(hit(&host, 0), None);
}

#[test]
fn visibility_edits_replay_into_presented_picking_snapshots() {
    let mut host = host();
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 0)));
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: false,
    }]))
    .unwrap();
    host.materialize_objects().unwrap();
    publish_all(&mut host);
    present(&mut host);
    assert_eq!(hit(&host, 0), None);
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: true,
    }]))
    .unwrap();
    publish_all(&mut host);
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 2)));
}

#[test]
fn batched_remove_and_add_survive_between_presentations() {
    let mut host = host();
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 0)));
    host.apply(RetainedUpdate::Objects(vec![
        SceneObjectEdit::Remove(ObjectId(0)),
        SceneObjectEdit::Add {
            id: ObjectId(0),
            object: object_at(0),
        },
    ]))
    .unwrap();
    publish_all(&mut host);
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 1)));
}

#[test]
fn batched_remove_and_add_survive_with_separate_presentations() {
    let mut host = host();
    present(&mut host);
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: false,
    }]))
    .unwrap();
    publish_all(&mut host);
    present(&mut host);
    assert_eq!(hit(&host, 0), None);
    host.apply(RetainedUpdate::Objects(vec![
        SceneObjectEdit::Remove(ObjectId(0)),
        SceneObjectEdit::Add {
            id: ObjectId(0),
            object: object_at(0),
        },
    ]))
    .unwrap();
    publish_all(&mut host);
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 2)));
}

#[test]
fn single_object_add_survives_remove_between_presentations() {
    let mut host = host();
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 0)));
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: false,
    }]))
    .unwrap();
    host.apply(RetainedUpdate::Remove(ObjectId(0))).unwrap();
    host.apply(RetainedUpdate::Add {
        id: ObjectId(0),
        object: object_at(0),
    })
    .unwrap();
    publish_all(&mut host);
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 3)));
}

#[test]
fn single_object_add_survives_remove_with_separate_presentations() {
    let mut host = host();
    present(&mut host);
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: false,
    }]))
    .unwrap();
    publish_all(&mut host);
    present(&mut host);
    assert_eq!(hit(&host, 0), None);
    host.apply(RetainedUpdate::Remove(ObjectId(0))).unwrap();
    publish_all(&mut host);
    host.apply(RetainedUpdate::Add {
        id: ObjectId(0),
        object: object_at(0),
    })
    .unwrap();
    publish_all(&mut host);
    present(&mut host);
    assert_eq!(hit(&host, 0), Some((ObjectId(0), 3)));
}

#[test]
fn an_id_added_again_after_a_hidden_removal_starts_visible_for_rebuilds_and_rollback() {
    let mut host = host();
    present(&mut host);
    host.apply(RetainedUpdate::Objects(vec![SceneObjectEdit::SetVisible {
        id: ObjectId(0),
        visible: false,
    }]))
    .unwrap();
    publish_all(&mut host);
    assert!(!host.visible_for_test(ObjectId(0)));
    assert_eq!(
        host.picking.published_visibility().get(&ObjectId(0)),
        Some(&false)
    );
    host.apply(RetainedUpdate::Objects(vec![
        SceneObjectEdit::Remove(ObjectId(0)),
        SceneObjectEdit::Add {
            id: ObjectId(0),
            object: object_at(0),
        },
    ]))
    .unwrap();
    publish_all(&mut host);
    assert!(host.visible_for_test(ObjectId(0)));
    assert_eq!(host.picking.published_visibility().get(&ObjectId(0)), None);
}
