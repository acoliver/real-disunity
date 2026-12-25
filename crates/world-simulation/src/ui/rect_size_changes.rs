//! One drainable set of size changes for the host's watched rectangle owners.
use glam::{UVec2, Vec2};
use rustc_hash::FxHashMap;

use crate::{ObjectHandle, World, WorldError};

#[derive(Clone, Debug, Default)]
pub(crate) struct RectSizeChanges {
    sizes: FxHashMap<ObjectHandle, Option<Vec2>>,
    dirty: FxHashMap<ObjectHandle, bool>,
    viewport: UVec2,
}

impl RectSizeChanges {
    pub(crate) fn has_watches(&self) -> bool {
        !self.sizes.is_empty()
    }

    pub(crate) fn mark(&mut self, object: ObjectHandle, revisit: bool) {
        if self.sizes.contains_key(&object) {
            *self.dirty.entry(object).or_default() |= revisit;
        }
    }

    pub(crate) fn forget(&mut self, object: ObjectHandle) {
        self.sizes.remove(&object);
        self.dirty.remove(&object);
    }
}

impl World {
    /// Subscribes one owner until the host unsubscribes it or the world retires it.
    pub fn watch_rect_size(&mut self, object: ObjectHandle, watch: bool) {
        if watch {
            self.rect_size_changes.sizes.entry(object).or_default();
            self.rect_size_changes.mark(object, true);
        } else {
            self.rect_size_changes.forget(object);
        }
    }

    /// Takes one snapshot before script delivery. A size that changes and changes back between
    /// snapshots is unchanged. Eligibility changes also expose the current size so a host can
    /// catch up a listener that missed a previous snapshot.
    pub fn take_rect_size_changes(
        &mut self,
        viewport: UVec2,
        mut changed: impl FnMut(ObjectHandle, Result<Vec2, WorldError>),
    ) -> Result<(), WorldError> {
        super::layout::check_viewport(viewport)?;
        let mut state = std::mem::take(&mut self.rect_size_changes);
        if state.viewport != viewport {
            state.viewport = viewport;
            for &object in state.sizes.keys() {
                state.dirty.entry(object).or_default();
            }
        }
        for (object, revisit) in state.dirty.drain() {
            let Some(previous) = state.sizes.get_mut(&object) else {
                continue;
            };
            match self.ui_extent(viewport, object) {
                Ok(Some(extent)) if revisit || *previous != Some(extent.size) => {
                    *previous = Some(extent.size);
                    changed(object, Ok(extent.size));
                }
                Ok(None) => *previous = None,
                Ok(Some(_)) => {}
                Err(error) => changed(object, Err(error)),
            }
        }
        self.rect_size_changes = state;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ComponentDesc, ComponentHandle, LocalTransform, ObjectDesc, ParentSpace, WorldSettings,
        ui::{Canvas, CanvasMode, RectTransform},
    };

    const VIEW: UVec2 = UVec2::new(640, 480);

    fn rect(world: &mut World, span: Vec2) -> (ObjectHandle, ComponentHandle) {
        let owner = world.create_object(ObjectDesc::default()).unwrap();
        let component = world
            .add_component(
                owner,
                ComponentDesc::RectTransform(RectTransform {
                    anchor_min: Vec2::ZERO,
                    anchor_max: span,
                    size_delta: Vec2::splat(10.),
                    ..Default::default()
                }),
            )
            .unwrap();
        (owner, component)
    }

    fn resize(world: &mut World, component: ComponentHandle, width: f32) {
        let ComponentDesc::RectTransform(mut rect) = world.component(component).unwrap().desc
        else {
            panic!("expected rect")
        };
        rect.size_delta.x = width;
        world
            .set_component(component, ComponentDesc::RectTransform(rect))
            .unwrap();
    }

    fn take(world: &mut World, viewport: UVec2) -> Vec<(ObjectHandle, Vec2)> {
        let mut rows = Vec::new();
        world
            .take_rect_size_changes(viewport, |owner, size| rows.push((owner, size.unwrap())))
            .unwrap();
        rows.sort_unstable_by_key(|row| row.0);
        rows
    }

    #[test]
    fn unrelated_edits_and_reverted_sizes_emit_nothing() {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let (owner, component) = rect(&mut world, Vec2::ZERO);
        let (unrelated, unrelated_component) = rect(&mut world, Vec2::ZERO);
        world.watch_rect_size(owner, true);
        assert_eq!(take(&mut world, VIEW), [(owner, Vec2::splat(10.))]);
        world
            .set_local_transform(
                unrelated,
                LocalTransform {
                    translation: glam::Vec3::ONE,
                    ..Default::default()
                },
            )
            .unwrap();
        resize(&mut world, unrelated_component, 90.);
        assert!(take(&mut world, VIEW).is_empty());
        resize(&mut world, component, 20.);
        assert_eq!(take(&mut world, VIEW), [(owner, Vec2::new(20., 10.))]);
        resize(&mut world, component, 30.);
        resize(&mut world, component, 20.);
        assert!(take(&mut world, VIEW).is_empty());
    }

    #[test]
    fn parent_resize_notifies_only_the_stretched_child() {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let (parent, component) = rect(&mut world, Vec2::ZERO);
        let (fixed, _) = rect(&mut world, Vec2::ZERO);
        let (stretched, _) = rect(&mut world, Vec2::ONE);
        for owner in [fixed, stretched] {
            world
                .set_parent(owner, Some(parent), ParentSpace::KeepLocal)
                .unwrap();
            world.watch_rect_size(owner, true);
        }
        assert_eq!(take(&mut world, VIEW).len(), 2);
        resize(&mut world, component, 20.);
        assert_eq!(take(&mut world, VIEW), [(stretched, Vec2::new(30., 20.))]);
    }

    #[test]
    fn pending_canvas_removal_restores_the_rect_size() {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let (owner, _) = rect(&mut world, Vec2::ZERO);
        let canvas = world
            .add_component(
                owner,
                ComponentDesc::Canvas(Canvas {
                    mode: CanvasMode::ScreenSpaceOverlay,
                    ..Default::default()
                }),
            )
            .unwrap();
        world.watch_rect_size(owner, true);
        assert_eq!(take(&mut world, VIEW), [(owner, VIEW.as_vec2())]);
        world.destroy_component(canvas).unwrap();
        assert_eq!(take(&mut world, VIEW), [(owner, Vec2::splat(10.))]);
    }

    #[test]
    fn viewport_updates_each_screen_rect_and_retired_watches_are_forgotten() {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let (first, _) = rect(&mut world, Vec2::ZERO);
        let (second, _) = rect(&mut world, Vec2::ZERO);
        for owner in [first, second] {
            world
                .add_component(
                    owner,
                    ComponentDesc::Canvas(Canvas {
                        mode: CanvasMode::ScreenSpaceOverlay,
                        ..Default::default()
                    }),
                )
                .unwrap();
            world.watch_rect_size(owner, true);
        }
        assert_eq!(take(&mut world, VIEW).len(), 2);
        let next = VIEW * 2;
        assert_eq!(
            take(&mut world, next),
            [(first, next.as_vec2()), (second, next.as_vec2())]
        );
        world.retire_subtree(first);
        assert_eq!(take(&mut world, VIEW), [(second, VIEW.as_vec2())]);
        world.watch_rect_size(second, false);
        assert!(take(&mut world, next).is_empty());
    }
}
