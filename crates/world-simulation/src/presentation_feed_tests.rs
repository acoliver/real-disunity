use crate::presentation_revisions::{
    ChangeChannels, ChangeKind, ChangeState, FeedChanges, FeedCursor,
};
use crate::{ObjectDesc, World, WorldSettings};

fn world() -> World {
    World::new(WorldSettings::default()).unwrap()
}

#[test]
fn feed_coalesces_per_generation_and_cursors_are_consumer_owned() {
    let mut world = world();
    let mut first = FeedCursor::default();
    let second = first;
    let object = world.create_object(ObjectDesc::default()).unwrap();
    world.set_layer(object, 2).unwrap();
    world.set_layer(object, 3).unwrap();
    let FeedChanges::Changes { cursor, batch } =
        world.feed_changes_since(first, ChangeChannels::ALL)
    else {
        panic!("initial reader should receive retained changes");
    };
    assert_eq!(
        batch
            .iter()
            .filter(|change| change.object == object && change.kind == ChangeKind::Object)
            .count(),
        1
    );
    assert!(
        batch
            .iter()
            .any(|change| change.object == object && change.kind == ChangeKind::Transform)
    );
    assert!(matches!(
        world.feed_changes_since(second, ChangeChannels::ALL),
        FeedChanges::Changes { .. }
    ));
    first = cursor;
    assert!(
        matches!(world.feed_changes_since(first, ChangeChannels::ALL), FeedChanges::Changes { batch, .. } if batch.is_empty())
    );
}

#[test]
fn feed_exposes_pending_retired_and_generation_bearing_component_changes() {
    let mut world = world();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let before = world.feed_cursor();
    world
        .destroy(object, crate::DestroyWhen::EndOfFrame)
        .unwrap();
    let FeedChanges::Changes { batch, .. } = world.feed_changes_since(before, ChangeChannels::ALL)
    else {
        panic!("pending destruction should be a delta");
    };
    assert!(
        batch
            .iter()
            .any(|change| change.object == object && change.state == ChangeState::Pending)
    );
}

#[test]
fn replaced_world_is_a_full_resync_for_a_prior_world_cursor() {
    let old = world();
    let cursor = old.feed_cursor();
    let replacement = world();
    assert!(matches!(
        replacement.feed_changes_since(cursor, ChangeChannels::ALL),
        FeedChanges::FullResync { .. }
    ));
}

#[test]
fn replay_gap_requires_full_resync() {
    let mut world = world();
    let cursor = world.feed_cursor();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    for layer in 0..=4200 {
        let layer = u8::try_from(layer % 32).expect("reduced layer fits in u8");
        world.set_layer(object, layer).unwrap();
    }
    assert!(matches!(
        world.feed_changes_since(cursor, ChangeChannels::ALL),
        FeedChanges::FullResync { .. }
    ));
}

#[test]
fn component_changes_reach_their_typed_presentation_channels() {
    let mut world = world();
    let camera_owner = world.create_object(ObjectDesc::default()).unwrap();
    let light_owner = world.create_object(ObjectDesc::default()).unwrap();
    let camera_cursor = world.feed_cursor();
    world
        .add_component(
            camera_owner,
            crate::ComponentDesc::Camera(crate::presentation::Camera::default()),
        )
        .unwrap();
    let FeedChanges::Changes { batch, .. } =
        world.feed_changes_since(camera_cursor, ChangeChannels::CAMERA)
    else {
        panic!("camera add should be a delta");
    };
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].kind, ChangeKind::Camera);
    assert_eq!(batch[0].object, camera_owner);

    let light_cursor = world.feed_cursor();
    world
        .add_component(
            light_owner,
            crate::ComponentDesc::Light(crate::presentation::Light::default()),
        )
        .unwrap();
    let FeedChanges::Changes { batch, .. } =
        world.feed_changes_since(light_cursor, ChangeChannels::LIGHT)
    else {
        panic!("light add should be a delta");
    };
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].kind, ChangeKind::Light);
    assert_eq!(batch[0].object, light_owner);
}

fn camera_feed_rows(world: &World, cursor: crate::FeedCursor) -> Vec<crate::FeedChange> {
    let FeedChanges::Changes { batch, .. } = world.feed_changes_since(cursor, ChangeChannels::ALL)
    else {
        panic!("a small batch should be a delta");
    };
    batch
        .into_iter()
        .filter(|change| change.kind == ChangeKind::Camera)
        .collect()
}

fn camera_at(world: &mut World, object: crate::ObjectHandle) -> crate::ComponentHandle {
    world
        .add_component(
            object,
            crate::ComponentDesc::Camera(crate::presentation::Camera::default()),
        )
        .unwrap()
}

/// A Hierarchy event over a subtree with a camera records the extra kind-None Camera row on the
/// moved object. A hierarchy event on an object without a camera below it, in a world that holds
/// a camera elsewhere, records no companion.
#[test]
fn a_hierarchy_event_reports_a_camera_companion_only_for_a_subtree_with_a_camera() {
    let mut world = world();
    let elsewhere = world.create_object(ObjectDesc::default()).unwrap();
    camera_at(&mut world, elsewhere);
    let root = world.create_object(ObjectDesc::default()).unwrap();
    let child = world.create_object(ObjectDesc::default()).unwrap();
    world
        .set_parent(child, Some(root), crate::ParentSpace::KeepLocal)
        .unwrap();
    let cursor = world.feed_cursor();
    world
        .set_parent(child, None, crate::ParentSpace::KeepLocal)
        .unwrap();
    let rows = camera_feed_rows(&world, cursor);
    assert!(
        rows.is_empty(),
        "a hierarchy event with no camera in its subtree records no companion: {rows:?}"
    );

    let leaf = world.create_object(ObjectDesc::default()).unwrap();
    let camera_owner = world.create_object(ObjectDesc::default()).unwrap();
    camera_at(&mut world, camera_owner);
    world
        .set_parent(camera_owner, Some(leaf), crate::ParentSpace::KeepLocal)
        .unwrap();
    let cursor = world.feed_cursor();
    world
        .set_parent(leaf, Some(root), crate::ParentSpace::KeepLocal)
        .unwrap();
    let rows = camera_feed_rows(&world, cursor);
    assert!(
        rows.iter()
            .any(|change| change.object == leaf && change.kind == ChangeKind::Camera),
        "a hierarchy event over a subtree with a camera records a companion: {rows:?}"
    );
}

/// Removing every camera retires the global camera count, so an event over a subtree that used
/// to hold a camera stops recording the companion.
#[test]
fn removing_every_camera_stops_the_camera_companion() {
    let mut world = world();
    let root = world.create_object(ObjectDesc::default()).unwrap();
    let camera_owner = world.create_object(ObjectDesc::default()).unwrap();
    let camera = camera_at(&mut world, camera_owner);
    world
        .set_parent(camera_owner, Some(root), crate::ParentSpace::KeepLocal)
        .unwrap();
    let cursor = world.feed_cursor();
    world.set_active(root, false).unwrap();
    assert!(
        camera_feed_rows(&world, cursor)
            .iter()
            .any(|change| change.object == root),
        "the camera over the subtree records the companion while a camera is live"
    );
    world.remove_component(camera).unwrap();
    let cursor = world.feed_cursor();
    world.set_active(root, true).unwrap();
    assert!(
        camera_feed_rows(&world, cursor)
            .iter()
            .all(|change| change.object != root),
        "an event with no camera anywhere records no companion"
    );
}

/// The companion follows the subtree at the moment of the event: once the camera leaves the
/// subtree, the next event over it records no companion.
#[test]
fn a_camera_leaving_the_subtree_stops_the_companion() {
    let mut world = world();
    let root = world.create_object(ObjectDesc::default()).unwrap();
    let other = world.create_object(ObjectDesc::default()).unwrap();
    let camera_owner = world.create_object(ObjectDesc::default()).unwrap();
    camera_at(&mut world, camera_owner);
    world
        .set_parent(camera_owner, Some(root), crate::ParentSpace::KeepLocal)
        .unwrap();
    let cursor = world.feed_cursor();
    world.set_active(root, false).unwrap();
    assert!(
        camera_feed_rows(&world, cursor)
            .iter()
            .any(|change| change.object == root),
        "the activity event records the companion while the camera is below"
    );
    world
        .set_parent(camera_owner, Some(other), crate::ParentSpace::KeepLocal)
        .unwrap();
    let cursor = world.feed_cursor();
    world.set_active(root, true).unwrap();
    assert!(
        camera_feed_rows(&world, cursor)
            .iter()
            .all(|change| change.object != root),
        "the event after the camera leaves the subtree records no companion"
    );
}

/// A camera below the subtree stays in the count, so a camera-only world still pays the walk;
/// retiring a camera on the event's own object still records the companion.
#[test]
fn a_camera_inside_the_subtree_still_reports_the_companion() {
    let mut world = world();
    let root = world.create_object(ObjectDesc::default()).unwrap();
    let child = world.create_object(ObjectDesc::default()).unwrap();
    let camera = camera_at(&mut world, child);
    world
        .set_parent(child, Some(root), crate::ParentSpace::KeepLocal)
        .unwrap();
    let cursor = world.feed_cursor();
    world.set_active(root, false).unwrap();
    assert!(
        camera_feed_rows(&world, cursor)
            .iter()
            .any(|change| change.object == root),
        "a camera below the subtree reports the companion"
    );
    world.remove_component(camera).unwrap();
    let cursor = world.feed_cursor();
    camera_at(&mut world, root);
    let rows = camera_feed_rows(&world, cursor);
    assert!(
        rows.iter()
            .any(|change| change.object == root && change.kind == ChangeKind::Camera),
        "the camera add itself reports the camera row: {rows:?}"
    );
}

/// The common case does not scan the component store: creating objects and firing hierarchy and
/// activity events with no camera anywhere visits no component arena slot. This is the
/// regression that made 300k creations quadratic.
#[test]
fn hierarchy_events_without_a_camera_never_scan_the_component_store() {
    let mut world = world();
    let objects: Vec<_> = (0..64)
        .map(|_| world.create_object(ObjectDesc::default()).unwrap())
        .collect();
    crate::handles::arena_visits();
    for &object in &objects {
        world.set_active(object, false).unwrap();
        world.set_active(object, true).unwrap();
        world
            .set_parent(object, None, crate::ParentSpace::KeepLocal)
            .unwrap();
    }
    assert_eq!(
        crate::handles::arena_visits(),
        0,
        "events in a camera-less world must not walk the component store"
    );
}

#[test]
fn rolled_back_typed_mutations_are_not_replayed() {
    let mut world = world();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let cursor = world.feed_cursor();
    world.stage_for_test();
    let component = world
        .add_component(
            object,
            crate::ComponentDesc::Camera(crate::presentation::Camera::default()),
        )
        .unwrap();
    world.roll_back_for_test();
    assert!(world.component(component).is_err());
    assert!(matches!(
        world.feed_changes_since(cursor, ChangeChannels::ALL),
        FeedChanges::Changes { batch, .. } if batch.is_empty()
    ));
}

/// Old World holds cameras and hundreds of thousands of components, and its loading frames fire
/// tens of thousands of activity and hierarchy events. Deciding whether an event's subtree holds
/// a camera must follow the cameras up their parents, never walk the component store.
#[test]
fn hierarchy_events_with_a_camera_never_scan_the_component_store() {
    let mut world = world();
    let rig = world.create_object(ObjectDesc::default()).unwrap();
    camera_at(&mut world, rig);
    let objects: Vec<_> = (0..64)
        .map(|_| {
            let object = world.create_object(ObjectDesc::default()).unwrap();
            world
                .add_component(
                    object,
                    crate::ComponentDesc::Light(crate::presentation::Light::default()),
                )
                .unwrap();
            object
        })
        .collect();
    crate::handles::arena_visits();
    for &object in &objects {
        world.set_active(object, false).unwrap();
        world.set_active(object, true).unwrap();
        world
            .set_parent(object, Some(rig), crate::ParentSpace::KeepLocal)
            .unwrap();
    }
    assert_eq!(
        crate::handles::arena_visits(),
        0,
        "events in a world with a camera must not walk the component store"
    );
}

/// The companion follows a camera through every ancestor of the event's object.
#[test]
fn the_camera_companion_follows_deep_cameras() {
    let mut world = world();
    let root = world.create_object(ObjectDesc::default()).unwrap();
    let mut parent = root;
    for _ in 0..6 {
        let child = world.create_object(ObjectDesc::default()).unwrap();
        world
            .set_parent(child, Some(parent), crate::ParentSpace::KeepLocal)
            .unwrap();
        parent = child;
    }
    camera_at(&mut world, parent);
    let cursor = world.feed_cursor();
    world.set_active(root, false).unwrap();
    assert!(
        camera_feed_rows(&world, cursor)
            .iter()
            .any(|change| change.object == root),
        "a camera six levels down reports the companion"
    );
}
