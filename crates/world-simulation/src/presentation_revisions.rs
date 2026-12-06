use std::sync::atomic::{AtomicU64, Ordering};

use crate::{ComponentDesc, World};

pub(crate) const HIERARCHY: usize = 0;
pub(crate) const ACTIVITY: usize = 1;
pub(crate) const ENABLED: usize = 2;
const RECT: usize = 3;
const TRANSFORM: usize = 4;
const REVISION_KINDS: usize = 5;

pub(crate) fn component_changes(
    before: Option<&ComponentDesc>,
    after: Option<&ComponentDesc>,
) -> u8 {
    use ComponentDesc as C;
    let mut changes = 0;
    if let Some(desc) = before.or(after) {
        match desc {
            C::Transform(_) if before != after => changes |= 1 << TRANSFORM,
            #[cfg(feature = "ui")]
            C::RectTransform(_) | C::Canvas(_) if before != after => changes |= 1 << RECT,
            C::Camera(_) if before != after => changes |= 1 << RECT,
            _ => {}
        }
    }
    if before.and_then(enabled) != after.and_then(enabled) {
        changes |= 1 << ENABLED;
    }
    changes
}

pub(crate) fn layout_presence(desc: &ComponentDesc) -> u8 {
    match desc {
        #[cfg(feature = "ui")]
        ComponentDesc::RectTransform(_) | ComponentDesc::Canvas(_) => 1 << RECT,
        ComponentDesc::Camera(_) => 1 << RECT,
        _ => 0,
    }
}

fn enabled(desc: &ComponentDesc) -> Option<bool> {
    use ComponentDesc as C;
    Some(match desc {
        C::AudioListener { enabled }
        | C::GUILayer { enabled }
        | C::FlareLayer { enabled }
        | C::Animator { enabled }
        | C::Skybox { enabled } => *enabled,
        C::Script { .. } => true, // Presence changes; the live flag is stored in Lifecycle.
        C::Camera(value) => value.enabled,
        C::Light(value) => value.enabled,
        C::GlobalLight2d(value) => value.enabled,
        C::Sprite(value) => value.enabled,
        C::Tilemap(value) => value.enabled,
        C::MeshRenderer(value) => value.switches.enabled,
        C::SortingGroup(value) => value.enabled,
        #[cfg(feature = "ui")]
        C::Canvas(value) => value.enabled,
        #[cfg(feature = "ui")]
        C::CanvasGroup(value) => value.enabled,
        #[cfg(feature = "ui")]
        C::Text(value) => value.enabled,
        _ => return None,
    })
}

impl World {
    pub(crate) fn note_presentation_components(&mut self, changes: u8) {
        for index in ENABLED..REVISION_KINDS {
            if changes & (1 << index) != 0 {
                self.note_presentation_change(index);
            }
        }
    }
}

/// Host-owned counters invalidating cached world presentation by mutation category.
pub struct PresentationRevisions([AtomicU64; REVISION_KINDS]);

impl PresentationRevisions {
    pub const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; REVISION_KINDS])
    }

    /// Counters are ordered Hierarchy, Activity, Enabled, `RectTransform`, Transform.
    pub fn counters(&self) -> &[AtomicU64; REVISION_KINDS] {
        &self.0
    }

    pub(crate) fn publish(&self, index: usize) {
        self.0[index]
            .fetch_update(Ordering::Release, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .expect("presentation revision overflow");
    }

    /// Invalidates every observed category after a host resets its world cache.
    pub fn invalidate_all(&self) {
        for index in 0..REVISION_KINDS {
            self.publish(index);
        }
    }
}

impl Default for PresentationRevisions {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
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
}
