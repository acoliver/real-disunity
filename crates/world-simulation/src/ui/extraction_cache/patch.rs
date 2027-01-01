//! Row patching for Render changes that leave the partition's shared inputs intact.
use super::{CanvasOrders, Partition, UiRefreshCounts};
use crate::presentation::Camera;
use crate::ui::FontBook;
use crate::ui::contribution::{ExtractionRows, partition_rows};
use crate::{ComponentHandle, ComponentKind, ComponentSnapshot, ObjectHandle, World};
use std::collections::BTreeSet;

impl CanvasOrders {
    /// The partition whose retained rows can be patched for a Render change of `object`.
    pub(super) fn patchable_root(
        &self,
        world: &World,
        object: ObjectHandle,
        revision: u64,
    ) -> Option<ObjectHandle> {
        let root = world.ui_partition_key(object)?;
        let partition = self.partitions.get(&root)?;
        if !partition.can_patch(object) || world.is_unpublished(object) {
            return None;
        }
        // Generic Render events on canvas/group hosts may change shared inputs. Only a
        // producer that knows the edit affects owner rows alone can bypass that rebuild.
        let hosts_shared_inputs = world.ui_has(object, |kind| {
            matches!(kind, ComponentKind::Canvas | ComponentKind::CanvasGroup)
        });
        (!hosts_shared_inputs || world.is_ui_rows_change(revision)).then_some(root)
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

    /// Refreshes the dirty partitions, then patches partitions with only owner-local row
    /// changes. A patch that cannot be applied refreshes its partition in full.
    pub(super) fn refresh_dirty(
        &mut self,
        world: &World,
        fonts: &FontBook,
        viewport: [u32; 2],
        camera: Option<&Camera>,
        mut counts: Option<&mut UiRefreshCounts>,
        mut changed: Option<&mut Vec<super::CanvasRefresh>>,
    ) -> Result<(), crate::WorldError> {
        for root in self.dirty.keys().copied().collect::<Vec<_>>() {
            let flags = self.dirty.get(&root).copied().unwrap_or_default();
            self.dirty_objects.remove(&root);
            self.refresh(world, fonts, viewport, camera, root)?;
            if let Some(counts) = counts.as_deref_mut() {
                counts.whole_refreshes += 1;
            }
            if let Some(changed) = changed.as_deref_mut() {
                self.record_refresh(changed, root, "whole", flags, 0);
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
                if let Some(changed) = changed.as_deref_mut() {
                    self.record_refresh(changed, root, "patch", super::ROWS, objects.len());
                }
            } else {
                self.mark(root, super::GROUPS | super::CLIPS);
                self.refresh(world, fonts, viewport, camera, root)?;
                if let Some(counts) = counts.as_deref_mut() {
                    counts.whole_refreshes += 1;
                    counts.fallbacks += 1;
                }
                if let Some(changed) = changed.as_deref_mut() {
                    self.record_refresh(changed, root, "fallback", super::ROWS, 0);
                }
            }
        }
        Ok(())
    }

    fn record_refresh(
        &self,
        changed: &mut Vec<super::CanvasRefresh>,
        root: ObjectHandle,
        kind: &'static str,
        flags: u8,
        changed_objects: usize,
    ) {
        let Some(partition) = self.partitions.get(&root) else {
            return;
        };
        changed.push(super::CanvasRefresh {
            root,
            kind,
            flags,
            changed_objects,
            draws: partition.rows.graphics.len(),
            nodes: partition.nodes.len(),
        });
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
                || world.is_unpublished(object)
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
            .partition_point(|(handle, _)| *handle <= entry.0);
        rows.graphics.insert(at, entry);
    }
}
