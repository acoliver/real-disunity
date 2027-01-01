//! Row building of a refreshed partition: every row, or only the rows of the objects that a
//! layout change or a waiting edit touched.
use super::Partition;
use super::inputs::RefreshInputs;
use super::patch::replace_rows;
use crate::ui::UiLayout;
use crate::ui::contribution::partition_rows;
use crate::{ComponentHandle, ComponentSnapshot, ObjectHandle, World, WorldError};
use std::collections::BTreeSet;

impl Partition {
    /// Takes the clips of edited objects into the retained clip lookup.
    pub(super) fn refresh_clips(&mut self, world: &World, edited: &BTreeSet<ObjectHandle>) {
        let Some(clips) = &mut self.clips else {
            return;
        };
        for &object in edited {
            let handles = world.owned_components(&[object]);
            let stored = handles
                .iter()
                .filter_map(|handle| world.component_store().get(handle.0));
            clips.refresh_object(object, stored);
        }
    }

    /// The objects whose rows are stale after only the layout changed, or `None` when every row
    /// is. Clips are measured in the rectangle of a canvas, so a changed canvas affects all rows.
    pub(super) fn stale_objects(
        &self,
        previous: Option<&Result<UiLayout, WorldError>>,
        edited: &BTreeSet<ObjectHandle>,
    ) -> Option<BTreeSet<ObjectHandle>> {
        let (Some(Ok(old)), Some(Ok(new)), Some(clips)) = (previous, &self.layout, &self.clips)
        else {
            return None;
        };
        if self.rows.graphic_error.is_some()
            || old.viewport != new.viewport
            || old.rects.len() != new.rects.len()
        {
            return None;
        }
        let mut stale = edited.clone();
        for (old, new) in old.rects.iter().zip(&new.rects) {
            if old.object != new.object {
                return None;
            }
            if old != new {
                if clips.roots().contains_key(&new.object) {
                    return None;
                }
                stale.insert(new.object);
            }
        }
        Some(stale)
    }

    /// Builds the rows of the `stale` objects, or of the whole partition without a set.
    pub(super) fn build_rows(
        &mut self,
        inputs: &RefreshInputs<'_>,
        components: &[&ComponentSnapshot],
        stale: Option<&BTreeSet<ObjectHandle>>,
    ) {
        let (Some(Ok(layout)), Some(clips)) = (&self.layout, &self.clips) else {
            return;
        };
        if stale.is_some_and(BTreeSet::is_empty) {
            return;
        }
        let published: Vec<_> = components
            .iter()
            .copied()
            .filter(|c| stale.is_none_or(|stale| stale.contains(&c.object)))
            .filter(|c| !inputs.world.is_unpublished(c.object))
            .collect();
        #[cfg(test)]
        crate::ui::extraction_tests::count(
            crate::ui::extraction_tests::Work::Rows,
            self.path.last().copied(),
        );
        let fresh = partition_rows(
            inputs.world,
            inputs.fonts,
            layout,
            &self.groups,
            clips,
            &published,
            inputs.camera,
        );
        if stale.is_none() {
            self.rows = fresh;
        } else if fresh.graphic_error.is_some() {
            // The whole build reports the first error in component order.
            self.build_rows(inputs, components, None);
        } else {
            let mut handles: Vec<ComponentHandle> = published.iter().map(|c| c.handle).collect();
            handles.sort_unstable();
            replace_rows(&mut self.rows, &handles, fresh);
        }
    }
}
