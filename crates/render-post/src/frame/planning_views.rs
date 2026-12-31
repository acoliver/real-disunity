//! The ordered view table while retained features are planning one frame or prefix.
use super::{AttachmentView, FrameError, ResourceRef};
use crate::plan_hash::{PlanMap, map_with_capacity};
use std::collections::hash_map::Entry;
use std::ops::Deref;

/// Borrows a frame's ordered view table and indexes it on the first checked append.
/// Subsequent features share the index without changing the order of the views.
pub struct PlanningViews<'a> {
    views: &'a mut Vec<AttachmentView>,
    by_resource: Option<PlanMap<ResourceRef, usize>>,
    prepared_marks: Vec<usize>,
}

impl<'a> PlanningViews<'a> {
    pub fn new(views: &'a mut Vec<AttachmentView>) -> Self {
        Self {
            views,
            by_resource: None,
            prepared_marks: Vec::new(),
        }
    }

    pub(crate) fn checkpoint(&self) -> (usize, usize) {
        (self.views.len(), self.prepared_marks.len())
    }

    pub(crate) fn rollback(&mut self, checkpoint: (usize, usize)) {
        let (view_len, mark_len) = checkpoint;
        for &index in &self.prepared_marks[mark_len..] {
            self.views[index].prepared = false;
        }
        self.prepared_marks.truncate(mark_len);
        self.views.truncate(view_len);
        self.by_resource = None;
    }

    /// Appends a view for the frame to validate with the rest of the plan.
    pub fn push(&mut self, view: AttachmentView) {
        if let Some(index) = &mut self.by_resource {
            index.insert(view.resource(), self.views.len());
        }
        self.views.push(view);
    }

    /// Appends new resources in input order. A resource already in the table keeps its view.
    ///
    /// # Errors
    /// [`FrameError::AttachmentHazard`] if the same resource names a different texture.
    /// The entire batch is refused in that case.
    pub fn extend_checked(&mut self, added: Vec<AttachmentView>) -> Result<(), FrameError> {
        if added.is_empty() {
            return Ok(());
        }
        let start = self.views.len();
        let index = self.by_resource.get_or_insert_with(|| {
            let mut index = map_with_capacity(start + added.len());
            // Check the last view for a name if a feature appended it more than once.
            index.extend(
                self.views
                    .iter()
                    .enumerate()
                    .map(|(i, v)| (v.resource(), i)),
            );
            index
        });
        for view in added {
            let resource = view.resource();
            match index.entry(resource) {
                Entry::Occupied(known) => {
                    if self.views[*known.get()].texture() != view.texture() {
                        for fresh in self.views.drain(start..) {
                            index.remove(&fresh.resource());
                        }
                        return Err(FrameError::AttachmentHazard(resource));
                    }
                }
                Entry::Vacant(fresh) => {
                    fresh.insert(self.views.len());
                    self.views.push(view);
                }
            }
        }
        Ok(())
    }

    /// Marks the first view of the resource as prepared, or appends it if absent. The caller
    /// checks texture identity and uniqueness of prepared writes before marking the batch.
    pub fn mark_prepared(&mut self, view: AttachmentView) {
        match self
            .views
            .iter_mut()
            .enumerate()
            .find(|(_, known)| known.resource() == view.resource())
        {
            Some((index, known)) => {
                if !known.prepared_contents() {
                    self.prepared_marks.push(index);
                }
                *known = known.clone().with_prepared_contents();
            }
            None => self.push(view.with_prepared_contents()),
        }
    }
}

impl Deref for PlanningViews<'_> {
    type Target = [AttachmentView];

    fn deref(&self) -> &Self::Target {
        self.views
    }
}

impl Extend<AttachmentView> for PlanningViews<'_> {
    fn extend<T: IntoIterator<Item = AttachmentView>>(&mut self, views: T) {
        for view in views {
            self.push(view);
        }
    }
}
