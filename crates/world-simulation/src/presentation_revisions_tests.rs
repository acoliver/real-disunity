use super::*;
use crate::{ComponentDesc, LocalTransform, ObjectDesc, ParentSpace, World, WorldSettings};
use glam::Vec3;

fn observed(world: &mut World) -> &'static PresentationRevisions {
    let counters = Box::leak(Box::new(PresentationRevisions::new()));
    world.observe_presentation_revisions(counters);
    counters
}

fn values(counters: &PresentationRevisions) -> [u64; REVISION_KINDS] {
    counters
        .counters()
        .each_ref()
        .map(|counter| counter.load(Ordering::Acquire))
}

fn world() -> World {
    World::new(WorldSettings::default()).unwrap()
}

#[test]
fn attaching_observer_invalidates_every_cached_category() {
    let mut world = world();
    let counters = observed(&mut world);
    assert_eq!(values(counters), [1; REVISION_KINDS]);
}

#[test]
fn hierarchy_and_activity_changes_are_separated_and_noops_are_silent() {
    let mut world = world();
    let counters = observed(&mut world);
    let parent = world.create_object(ObjectDesc::default()).unwrap();
    let child = world.create_object(ObjectDesc::default()).unwrap();
    assert_eq!(values(counters), [3, 1, 1, 1, 3]);

    world
        .set_parent(child, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    assert_eq!(values(counters), [4, 1, 1, 1, 3]);
    world
        .set_parent(child, Some(parent), ParentSpace::KeepLocal)
        .unwrap();
    assert_eq!(values(counters), [4, 1, 1, 1, 3]);

    world.set_active(parent, false).unwrap();
    assert_eq!(values(counters), [4, 2, 1, 1, 3]);
    world.set_active(parent, false).unwrap();
    assert_eq!(values(counters), [4, 2, 1, 1, 3]);
}

#[test]
fn component_add_remove_and_retirement_publish_category_changes() {
    let mut world = world();
    let counters = observed(&mut world);
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let sprite = world
        .add_component(
            object,
            ComponentDesc::Sprite(crate::presentation::SpriteRenderer::default()),
        )
        .unwrap();
    assert_eq!(values(counters), [2, 1, 2, 1, 2]);
    let disabled = crate::presentation::SpriteRenderer {
        enabled: false,
        ..crate::presentation::SpriteRenderer::default()
    };
    world
        .set_component(sprite, ComponentDesc::Sprite(disabled))
        .unwrap();
    assert_eq!(values(counters), [2, 1, 3, 1, 2]);
    world.remove_component(sprite).unwrap();
    assert_eq!(values(counters), [2, 1, 4, 1, 2]);
}

#[test]
fn transform_mutations_publish_once_and_equal_values_are_silent() {
    let mut world = world();
    let counters = observed(&mut world);
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let moved = LocalTransform {
        translation: Vec3::X,
        ..LocalTransform::default()
    };
    world.set_local_transform(object, moved).unwrap();
    assert_eq!(values(counters), [2, 1, 1, 1, 3]);
    world.set_local_transform(object, moved).unwrap();
    assert_eq!(values(counters), [2, 1, 1, 1, 3]);
}

#[test]
fn script_enabled_changes_publish_enabled_revision_only() {
    let mut world = world();
    let counters = observed(&mut world);
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let script = world
        .add_component(
            object,
            ComponentDesc::Script {
                assembly: "Game".into(),
                type_name: "Actor".into(),
            },
        )
        .unwrap();
    world.set_script_enabled(script, true).unwrap();
    assert_eq!(values(counters), [2, 1, 2, 1, 2]);
    world.set_script_enabled(script, false).unwrap();
    assert_eq!(values(counters), [2, 1, 3, 1, 2]);
    world.set_script_enabled(script, false).unwrap();
    assert_eq!(values(counters), [2, 1, 3, 1, 2]);
}

#[test]
fn successful_edit_batch_publishes_after_commit() {
    let mut world = world();
    let counters = observed(&mut world);
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let before = values(counters);
    world
        .apply_edits(&[crate::ObjectEdit::Translation(object, Vec3::Z)])
        .unwrap();
    let mut expected = before;
    expected[4] += 1;
    assert_eq!(values(counters), expected);
}

#[test]
fn failed_transaction_rollback_does_not_publish_staged_revisions() {
    let mut world = world();
    let counters = observed(&mut world);
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let before = values(counters);
    world.stage_for_test();
    world
        .set_local_transform(
            object,
            LocalTransform {
                translation: Vec3::Y,
                ..LocalTransform::default()
            },
        )
        .unwrap();
    world.roll_back_for_test();
    assert_eq!(values(counters), before);
}

#[cfg(feature = "ui")]
#[test]
fn rect_transform_edits_publish_rect_revision() {
    let mut world = world();
    let counters = observed(&mut world);
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let desc = ComponentDesc::RectTransform(crate::ui::RectTransform::default());
    let rect = world.add_component(object, desc).unwrap();
    let updated = crate::ui::RectTransform {
        anchored_position: glam::Vec2::X,
        ..Default::default()
    };
    world
        .set_component(rect, ComponentDesc::RectTransform(updated))
        .unwrap();
    assert_eq!(values(counters), [2, 1, 1, 3, 2]);
}

#[cfg(feature = "ui")]
#[test]
fn marking_an_owner_pending_invalidates_layout_for_an_already_pending_rect() {
    let mut world = world();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let rect = world
        .add_component(
            object,
            ComponentDesc::RectTransform(crate::ui::RectTransform::default()),
        )
        .unwrap();
    let viewport = glam::UVec2::new(640, 480);
    world.destroy_component(rect).unwrap();
    assert!(world.ui_extent(viewport, object).unwrap().is_none());
    let before = world.presentation_revisions();
    world
        .destroy(object, crate::DestroyWhen::EndOfFrame)
        .unwrap();
    assert!(world.ui_extent(viewport, object).unwrap().is_some());
    assert_eq!(world.presentation_revisions()[RECT], before[RECT] + 1);
}

#[test]
fn cursor_reports_render_transform_hierarchy_and_activity_changes() {
    let mut world = world();
    let mut cursor = PresentationCursor::default();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let mesh = world
        .add_component(
            object,
            ComponentDesc::MeshFilter(crate::MeshFilter {
                mesh: 1,
                drawn_mesh: 2,
            }),
        )
        .unwrap();
    world
        .set_component(
            mesh,
            ComponentDesc::MeshFilter(crate::MeshFilter {
                mesh: 3,
                drawn_mesh: 4,
            }),
        )
        .unwrap();
    world.set_layer(object, 2).unwrap();
    world.set_active(object, false).unwrap();

    let PresentationChanges::Changes {
        cursor: next,
        changes,
    } = world.changes_since(cursor, PresentationKinds::ALL)
    else {
        panic!("new cursor unexpectedly requires a full resync");
    };
    assert!(
        changes
            .iter()
            .any(|change| change.kind == PresentationKind::Render)
    );
    assert!(
        changes
            .iter()
            .any(|change| change.kind == PresentationKind::Transform)
    );
    assert!(
        changes
            .iter()
            .any(|change| change.kind == PresentationKind::Hierarchy)
    );
    assert!(
        changes
            .iter()
            .any(|change| change.kind == PresentationKind::Activity)
    );
    assert_eq!(
        world.changes_since(cursor, PresentationKinds::ALL),
        PresentationChanges::Changes {
            cursor: next,
            changes: changes.clone()
        }
    );
    cursor = next;
    world.remove_component(mesh).unwrap();
    let PresentationChanges::Changes {
        cursor: next,
        changes,
    } = world.changes_since(cursor, PresentationKinds::RENDER)
    else {
        panic!("component removal unexpectedly requires a full resync");
    };
    assert!(
        changes
            .iter()
            .any(|change| change.deleted && change.kind == PresentationKind::Render)
    );
    assert!(next.0 > cursor.0);
    world.destroy_object(object).unwrap();
    let changes = world.changes_since(next, PresentationKinds::ALL);
    assert!(
        matches!(changes, PresentationChanges::Changes { changes, .. }
        if changes.iter().any(|change| change.deleted && change.object == object))
    );
}

#[test]
fn cursor_ignores_rolled_back_changes_and_resyncs_when_history_is_bounded() {
    let mut world = world();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let cursor = PresentationCursor(world.next_presentation_change);
    world.stage_for_test();
    world
        .set_local_transform(
            object,
            LocalTransform {
                translation: Vec3::X,
                ..LocalTransform::default()
            },
        )
        .unwrap();
    world.roll_back_for_test();
    assert_eq!(
        world.changes_since(cursor, PresentationKinds::ALL),
        PresentationChanges::Changes {
            cursor,
            changes: Vec::new()
        }
    );

    for index in 0..=CHANGE_LOG_LIMIT + 1 {
        world.set_layer(object, u8::from(index % 2 != 0)).unwrap();
    }
    assert!(matches!(
        world.changes_since(cursor, PresentationKinds::ALL),
        PresentationChanges::FullResync { .. }
    ));
}

#[cfg(feature = "ui")]
#[test]
fn text_content_changes_publish_render_events() {
    let mut world = world();
    let object = world.create_object(ObjectDesc::default()).unwrap();
    let mut fonts = crate::ui::FontBook::new(crate::ui::UiLimits::default()).unwrap();
    let font = fonts.register(crate::ui_font::font()).unwrap();
    let mut text = crate::ui::TextRun::new(font);
    let handle = world
        .add_component(object, ComponentDesc::Text(text.clone()))
        .unwrap();
    let cursor = PresentationCursor(world.next_presentation_change);
    text.text = "updated".into();
    world
        .set_component(handle, ComponentDesc::Text(text))
        .unwrap();
    assert!(matches!(
        world.changes_since(cursor, PresentationKinds::RENDER),
        PresentationChanges::Changes { changes, .. }
            if changes.iter().any(|change| change.kind == PresentationKind::Render)
    ));
}
