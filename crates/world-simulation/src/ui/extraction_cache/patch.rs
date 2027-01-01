//! Row patching for Render changes that leave the partition's shared inputs intact.
use super::{CanvasOrders, Cause, Partition, UiRefreshCounts};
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
        cause: Cause,
    ) {
        if patch_root == Some(root) {
            self.dirty_objects.entry(root).or_default().insert(object);
        } else {
            self.mark_cause(root, flags, cause);
        }
    }

    /// Refreshes the dirty partitions, then patches partitions with only owner-local row
    /// changes. A patch that cannot be applied refreshes its partition in full.
    pub(super) fn refresh_dirty(
        &mut self,
        inputs: &super::inputs::RefreshInputs<'_>,
        mut counts: Option<&mut UiRefreshCounts>,
        mut parts: Option<&mut super::RefreshTimes>,
        mut changed: Option<&mut Vec<super::CanvasRefresh>>,
    ) -> Result<(), crate::WorldError> {
        for root in self.dirty.keys().copied().collect::<Vec<_>>() {
            let flags = self.dirty.get(&root).copied().unwrap_or_default();
            let edited = self.dirty_objects.remove(&root).unwrap_or_default();
            let previous_rects_started = parts.as_deref_mut().map(std::time::Instant::now);
            let previous_rects = counts.as_ref().and_then(|_| {
                self.partitions.get(&root).and_then(|partition| {
                    partition.layout.as_ref()?.as_ref().ok().map(|layout| {
                        layout
                            .rects
                            .iter()
                            .map(|rect| (rect.object, rect.clone()))
                            .collect::<std::collections::BTreeMap<_, _>>()
                    })
                })
            });
            if let Some(started) = previous_rects_started {
                if let Some(parts) = parts.as_deref_mut() {
                    parts.counting += started.elapsed();
                }
            }
            self.refresh(inputs, root, &edited, parts.as_deref_mut())?;
            let causes = self.dirty_causes.remove(&root).unwrap_or_default();
            let counting_started = parts.as_deref_mut().map(|_| std::time::Instant::now());
            if let Some(counts) = counts.as_deref_mut() {
                counts.whole_refreshes += 1;
                if let Some(partition) = self.partitions.get(&root) {
                    causes.add_counts(&mut counts.causes);
                    add_partition_shape_counts(inputs.world, partition, counts);
                    let layout = partition
                        .layout
                        .as_ref()
                        .and_then(|layout| layout.as_ref().ok());
                    counts.changed_rectangles +=
                        changed_rectangles(previous_rects.as_ref(), layout) as u64;
                }
            }
            if let Some(started) = counting_started {
                if let Some(parts) = parts.as_deref_mut() {
                    parts.counting += started.elapsed();
                }
            }
            if let Some(changed) = changed.as_deref_mut() {
                self.record_refresh(changed, root, "whole", flags, 0);
            }
        }
        while let Some(root) = self.dirty_objects.keys().next().copied() {
            let objects = self.dirty_objects.remove(&root).unwrap_or_default();
            let rows = parts.as_deref_mut().map(|parts| &mut parts.rows);
            let patched = super::timed(rows, || {
                self.partitions.get_mut(&root).is_some_and(|partition| {
                    partition.refresh_objects(inputs.world, inputs.fonts, inputs.camera, &objects)
                })
            });
            if patched {
                if let Some(counts) = counts.as_deref_mut() {
                    counts.leaf_patches += objects.len() as u64;
                }
                if let Some(changed) = changed.as_deref_mut() {
                    self.record_refresh(changed, root, "patch", super::ROWS, objects.len());
                }
            } else {
                self.mark(root, super::GROUPS | super::CLIPS);
                let previous_rects_started = parts.as_deref_mut().map(std::time::Instant::now);
                let previous_rects = counts.as_ref().and_then(|_| {
                    self.partitions.get(&root).and_then(|partition| {
                        partition.layout.as_ref()?.as_ref().ok().map(|layout| {
                            layout
                                .rects
                                .iter()
                                .map(|rect| (rect.object, rect.clone()))
                                .collect::<std::collections::BTreeMap<_, _>>()
                        })
                    })
                });
                if let Some(started) = previous_rects_started {
                    if let Some(parts) = parts.as_deref_mut() {
                        parts.counting += started.elapsed();
                    }
                }
                self.refresh(inputs, root, &objects, parts.as_deref_mut())?;
                let counting_started = parts.as_deref_mut().map(|_| std::time::Instant::now());
                if let Some(counts) = counts.as_deref_mut() {
                    counts.whole_refreshes += 1;
                    counts.fallbacks += 1;
                    if let Some(partition) = self.partitions.get(&root) {
                        add_partition_shape_counts(inputs.world, partition, counts);
                        let layout = partition
                            .layout
                            .as_ref()
                            .and_then(|layout| layout.as_ref().ok());
                        counts.changed_rectangles +=
                            changed_rectangles(previous_rects.as_ref(), layout) as u64;
                    }
                }
                if let Some(started) = counting_started {
                    if let Some(parts) = parts.as_deref_mut() {
                        parts.counting += started.elapsed();
                    }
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

fn changed_rectangles(
    previous: Option<&std::collections::BTreeMap<ObjectHandle, crate::ui::RectLayout>>,
    current: Option<&crate::ui::UiLayout>,
) -> usize {
    let Some(current) = current else { return 0 };
    let Some(previous) = previous else {
        return current.rects.len();
    };
    let current = current
        .rects
        .iter()
        .map(|rect| (rect.object, rect))
        .collect::<std::collections::BTreeMap<_, _>>();
    previous
        .keys()
        .chain(current.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|object| previous.get(*object) != current.get(*object).copied())
        .count()
}

fn add_partition_shape_counts(world: &World, partition: &Partition, counts: &mut UiRefreshCounts) {
    counts.nodes += partition.nodes.len() as u64;
    let layout = partition
        .layout
        .as_ref()
        .and_then(|layout| layout.as_ref().ok());
    let rectangles = layout.map_or(0, |layout| layout.rects.len());
    let candidates = world
        .owned_components(&partition.nodes)
        .into_iter()
        .filter(|handle| {
            world.component(*handle).is_ok_and(|component| {
                matches!(component.desc, crate::ComponentDesc::RectTransform(_))
            })
        })
        .count();
    counts.rectangles += rectangles as u64;
    counts.hidden_rectangles += candidates.saturating_sub(rectangles) as u64;
    counts.changed_rectangles += rectangles as u64;
}

impl Partition {
    /// Whether the retained output can take a patch for `object`.
    fn can_patch(&self, object: ObjectHandle) -> bool {
        self.preorder.contains_key(&object)
            && self.clips.is_some()
            && matches!(self.layout, Some(Ok(_)))
            && self.rows.graphic_error.is_none()
    }

    /// Rebuilds the rows and the clips of the objects in one pass over the partition's layout.
    /// Returns false, with the partition left for a full refresh, when a row of the objects
    /// fails or an object cannot be patched.
    pub(super) fn refresh_objects(
        &mut self,
        world: &World,
        fonts: &FontBook,
        camera: Option<&Camera>,
        objects: &BTreeSet<ObjectHandle>,
    ) -> bool {
        if !objects
            .iter()
            .all(|&object| self.can_patch(object) && !world.is_unpublished(object))
        {
            return false;
        }
        let (Some(Ok(layout)), Some(clips)) = (&self.layout, &mut self.clips) else {
            return false;
        };
        let stored = |handle: &ComponentHandle| world.component_store().get(handle.0);
        for &object in objects {
            let handles = world.owned_components(&[object]);
            clips.refresh_object(object, handles.iter().filter_map(stored));
        }
        let nodes: Vec<_> = objects.iter().copied().collect();
        let handles = world.owned_components(&nodes);
        let components: Vec<&ComponentSnapshot> = handles.iter().filter_map(stored).collect();
        #[cfg(test)]
        crate::ui::extraction_tests::count(
            crate::ui::extraction_tests::Work::Rows,
            self.path.last().copied(),
        );
        // Each call indexes every rectangle of the partition, so the objects share one call.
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
        true
    }
}

/// Replaces the rows of the components in the sorted `handles`, keeping the handle order the
/// rows of a whole partition have. The sorts are stable, so a mask stays before its pop.
pub(super) fn replace_rows(
    rows: &mut ExtractionRows,
    handles: &[ComponentHandle],
    fresh: ExtractionRows,
) {
    let kept = |handle: &ComponentHandle| handles.binary_search(handle).is_err();
    rows.texts.retain(|(handle, _)| kept(handle));
    rows.graphics.retain(|(handle, _)| kept(handle));
    rows.texts.extend(fresh.texts);
    rows.graphics.extend(fresh.graphics);
    rows.texts.sort_by_key(|(handle, _)| *handle);
    rows.graphics.sort_by_key(|(handle, _)| *handle);
}
