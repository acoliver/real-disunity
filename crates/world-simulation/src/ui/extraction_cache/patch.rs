//! Row patching for a Render change on a leaf object: its rows are rebuilt alone, because
//! nothing it holds can change the groups, clips of other objects, layout or topology of the
//! partition.
use super::{CanvasOrders, Partition, UiRefreshCounts};
use crate::presentation::Camera;
use crate::ui::FontBook;
use crate::ui::contribution::{ExtractionRows, partition_rows};
use crate::{ComponentHandle, ComponentSnapshot, ObjectHandle, World};
use std::collections::BTreeSet;

impl World {
    /// Whether a Render change of `object` can only change the rows and the clip of `object`
    /// itself: the object is published and holds neither a canvas, whose descendants and
    /// roots depend on it, nor a canvas group, whose alpha reaches its descendants.
    pub(in crate::ui) fn ui_leaf_render(&self, object: ObjectHandle) -> bool {
        !self.is_unpublished(object)
            && !self.ui_has(object, |kind| {
                matches!(
                    kind,
                    crate::ComponentKind::Canvas | crate::ComponentKind::CanvasGroup
                )
            })
    }
}

impl CanvasOrders {
    /// The partition whose retained rows can be patched for a Render change of `object`.
    pub(super) fn patchable_root(
        &self,
        world: &World,
        object: ObjectHandle,
    ) -> Option<ObjectHandle> {
        let root = world.ui_partition_key(object)?;
        let partition = self.partitions.get(&root)?;
        (partition.can_patch(object) && world.ui_leaf_render(object)).then_some(root)
    }

    pub(super) fn mark_render(
        &mut self,
        root: ObjectHandle,
        flags: u8,
        object: ObjectHandle,
        patch_root: Option<ObjectHandle>,
    ) {
        if patch_root == Some(root) {
            self.dirty_objects.entry(root).or_default().insert(object);
        } else {
            self.mark(root, flags);
        }
    }

    /// Refreshes the dirty partitions, then patches the partitions whose only changes are leaf
    /// Render changes. A patch that cannot be applied refreshes its partition in full.
    pub(super) fn refresh_dirty(
        &mut self,
        world: &World,
        fonts: &FontBook,
        viewport: [u32; 2],
        camera: Option<&Camera>,
        mut counts: Option<&mut UiRefreshCounts>,
    ) -> Result<(), crate::WorldError> {
        for root in self.dirty.keys().copied().collect::<Vec<_>>() {
            self.dirty_objects.remove(&root);
            self.refresh(world, fonts, viewport, camera, root)?;
            if let Some(counts) = counts.as_deref_mut() {
                counts.whole_refreshes += 1;
            }
        }
        while let Some(root) = self.dirty_objects.keys().next().copied() {
            let objects = self.dirty_objects.remove(&root).unwrap_or_default();
            let patched = self
                .partitions
                .get_mut(&root)
                .is_some_and(|partition| partition.refresh_objects(world, fonts, camera, &objects));
            if patched {
                if let Some(counts) = counts.as_deref_mut() {
                    counts.leaf_patches += objects.len() as u64;
                }
            } else {
                self.mark(root, super::GROUPS | super::CLIPS);
                self.refresh(world, fonts, viewport, camera, root)?;
                if let Some(counts) = counts.as_deref_mut() {
                    counts.whole_refreshes += 1;
                    counts.fallbacks += 1;
                }
            }
        }
        Ok(())
    }
}

impl Partition {
    /// Whether the retained output can take a patch for `object`.
    fn can_patch(&self, object: ObjectHandle) -> bool {
        self.preorder.contains_key(&object)
            && self.clips.is_some()
            && matches!(self.layout, Some(Ok(_)))
            && self.rows.graphic_error.is_none()
    }

    /// Rebuilds the rows and the clip of each object. Returns false, with the partition left for
    /// a full refresh, when a row of the objects fails or an object cannot be patched.
    pub(super) fn refresh_objects(
        &mut self,
        world: &World,
        fonts: &FontBook,
        camera: Option<&Camera>,
        objects: &BTreeSet<ObjectHandle>,
    ) -> bool {
        let (Some(Ok(layout)), Some(clips)) = (&self.layout, &mut self.clips) else {
            return false;
        };
        for &object in objects {
            if !self.preorder.contains_key(&object)
                || !world.ui_leaf_render(object)
                || self.rows.graphic_error.is_some()
            {
                return false;
            }
            let handles = world.owned_components(&[object]);
            let components: Vec<&ComponentSnapshot> = handles
                .iter()
                .filter_map(|handle| world.component_store().get(handle.0))
                .collect();
            clips.refresh_object(object, components.iter().copied());
            #[cfg(test)]
            crate::ui::extraction_tests::count(
                crate::ui::extraction_tests::Work::Rows,
                self.path.last().copied(),
            );
            let fresh = partition_rows(
                world,
                fonts,
                layout,
                &self.groups,
                clips,
                &components,
                camera,
            );
            if fresh.graphic_error.is_some() {
                return false;
            }
            replace_rows(&mut self.rows, &handles, fresh);
        }
        true
    }
}

/// Replaces the rows of the components in `handles`, keeping the handle order the rows of a
/// whole partition have.
fn replace_rows(rows: &mut ExtractionRows, handles: &[ComponentHandle], fresh: ExtractionRows) {
    rows.texts.retain(|(handle, _)| !handles.contains(handle));
    rows.graphics
        .retain(|(handle, _)| !handles.contains(handle));
    for entry in fresh.texts {
        let at = rows.texts.partition_point(|(handle, _)| *handle < entry.0);
        rows.texts.insert(at, entry);
    }
    for entry in fresh.graphics {
        let at = rows
            .graphics
            .partition_point(|(handle, _)| *handle < entry.0);
        rows.graphics.insert(at, entry);
    }
}
