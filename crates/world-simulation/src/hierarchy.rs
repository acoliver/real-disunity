use crate::managed_revisions::ReadKind;
use crate::presentation_revisions::{ACTIVITY, HIERARCHY};
use crate::{LocalTransform, MutationId, ObjectHandle, World, WorldError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParentSpace {
    KeepLocal,
    KeepWorld,
}

impl World {
    pub(crate) fn attach_parent(
        &mut self,
        object: ObjectHandle,
        parent: Option<ObjectHandle>,
    ) -> Result<(), WorldError> {
        let previous_parent = self.parent(object)?;
        let previous_active = (previous_parent != parent)
            .then(|| self.active_in_hierarchy(object))
            .transpose()?;
        let previous = std::mem::replace(
            &mut self
                .objects
                .get_mut(object.0)
                .ok_or(WorldError::StaleObject(object))?
                .parent,
            parent,
        );
        self.relink_child(object, previous, parent);
        if previous != parent {
            self.graphics.ui_parts_epoch += 1;
            self.note_managed_change(object, ReadKind::Parent);
            self.note_managed_change(object, ReadKind::Flags);
            self.note_presentation_change(HIERARCHY);
            self.note_presentation_event(
                object,
                crate::presentation_revisions::PresentationKind::Hierarchy,
                false,
            );
            if previous_active != Some(self.active_in_hierarchy(object)?) {
                self.note_presentation_change(ACTIVITY);
                self.note_presentation_event(
                    object,
                    crate::presentation_revisions::PresentationKind::Activity,
                    false,
                );
            }
        }
        self.note_drawables_changed();
        self.record_change(crate::journal::Change::Parent(object));
        if parent.is_some_and(|parent| self.lifetime.objects.contains(&parent)) {
            self.destroy(object, crate::DestroyWhen::EndOfFrame)?;
        }
        Ok(())
    }

    /// Moves `object` between the child sets of its old and new parents. A parent that is no
    /// longer stored has no set to update.
    pub(crate) fn relink_child(
        &mut self,
        object: ObjectHandle,
        previous: Option<ObjectHandle>,
        parent: Option<ObjectHandle>,
    ) {
        if previous != parent {
            for owner in previous.into_iter().chain(parent) {
                self.note_managed_change(owner, ReadKind::Children);
            }
        }
        if let Some(old) = previous.and_then(|old| self.objects.get_mut(old.0)) {
            old.children.remove(&object);
        }
        if let Some(new) = parent.and_then(|new| self.objects.get_mut(new.0)) {
            new.children.insert(object);
        }
    }

    /// Signals a host-only sibling reorder without changing native child-set order.
    pub fn notify_sibling_order(&mut self, object: ObjectHandle) -> Result<(), WorldError> {
        if let Some(parent) = self.parent(object)? {
            self.note_managed_change(parent, ReadKind::Children);
        }
        self.note_presentation_change(HIERARCHY);
        self.graphics.note_unattributed_layout();
        Ok(())
    }

    pub fn parent(&self, object: ObjectHandle) -> Result<Option<ObjectHandle>, WorldError> {
        Ok(self.live_object(object)?.parent)
    }

    pub fn children(&self, object: ObjectHandle) -> Result<Vec<ObjectHandle>, WorldError> {
        Ok(self.live_object(object)?.children.iter().copied().collect())
    }

    /// Every live object below any of `roots`, excluding the roots themselves unless one is
    /// below another. Walks the stored child sets from the roots. Stale roots are ignored. The
    /// result is in handle order.
    pub fn descendants(&self, roots: &[ObjectHandle]) -> Vec<ObjectHandle> {
        if roots.is_empty() {
            return Vec::new();
        }
        let mut found = std::collections::BTreeSet::new();
        let mut pending: Vec<_> = roots.to_vec();
        while let Some(object) = pending.pop() {
            if let Ok(stored) = self.live_object(object) {
                for &child in &stored.children {
                    if self.object_alive(child) && found.insert(child) {
                        pending.push(child);
                    }
                }
            }
        }
        found.into_iter().collect()
    }

    pub(crate) fn subtree(&self, root: ObjectHandle) -> Result<Vec<ObjectHandle>, WorldError> {
        self.live_object(root)?;
        let mut result = Vec::new();
        let mut pending = vec![root];
        while let Some(object) = pending.pop() {
            result.push(object);
            pending.extend(self.children(object)?.into_iter().rev());
        }
        Ok(result)
    }

    pub fn active_in_hierarchy(&self, object: ObjectHandle) -> Result<bool, WorldError> {
        let mut current = Some(object);
        while let Some(handle) = current {
            if self.is_unpublished(handle) || !self.live_object(handle)?.active {
                return Ok(false);
            }
            current = self.parent(handle)?;
        }
        Ok(true)
    }

    pub fn set_parent(
        &mut self,
        object: ObjectHandle,
        parent: Option<ObjectHandle>,
        space: ParentSpace,
    ) -> Result<MutationId, WorldError> {
        self.live_object(object)?;
        let mut current = parent;
        while let Some(handle) = current {
            self.live_object(handle)?;
            if handle == object {
                return Err(WorldError::HierarchyCycle);
            }
            current = self.parent(handle)?;
        }
        let local = match space {
            ParentSpace::KeepLocal => self.local_transform(object)?,
            ParentSpace::KeepWorld => self.local_from_world(
                parent,
                self.world_matrix(object)?,
                self.world_rotation(object)?,
            )?,
        };
        let mutation = self.reserve_mutation()?;
        self.set_local_transform(object, local)?;
        self.attach_parent(object, parent)?;
        let nodes = self.subtree(object)?;
        self.refresh_lifecycle(&nodes, mutation);
        Ok(mutation)
    }

    pub fn set_active(
        &mut self,
        object: ObjectHandle,
        active: bool,
    ) -> Result<MutationId, WorldError> {
        let nodes = self.subtree(object)?;
        let changed = self.live_object(object)?.active != active;
        let mutation = self.reserve_mutation()?;
        self.objects
            .get_mut(object.0)
            .ok_or(WorldError::StaleObject(object))?
            .active = active;
        if changed {
            self.graphics.ui_parts_epoch += 1;
            self.note_managed_change(object, ReadKind::Flags);
            self.note_presentation_change(ACTIVITY);
            self.note_presentation_event(
                object,
                crate::presentation_revisions::PresentationKind::Activity,
                false,
            );
        }
        self.note_drawables_changed();
        self.record_change(crate::journal::Change::Properties(object));
        self.spatial_touch(object);
        self.refresh_lifecycle(&nodes, mutation);
        Ok(mutation)
    }

    /// Queues `Awake` and `OnEnable` for scripts on `object` and its children that are now
    /// eligible, without changing whether any object is active. Objects in an open
    /// construction receive no work until it is published.
    pub fn wake(&mut self, object: ObjectHandle) -> Result<MutationId, WorldError> {
        let nodes = self.subtree(object)?;
        let mutation = self.reserve_mutation()?;
        self.refresh_lifecycle(&nodes, mutation);
        Ok(mutation)
    }

    pub(crate) fn local_from_world(
        &self,
        parent: Option<ObjectHandle>,
        matrix: glam::Mat4,
        rotation: glam::Quat,
    ) -> Result<LocalTransform, WorldError> {
        let (local, local_rotation) = if let Some(parent) = parent {
            let parent_matrix = self.world_matrix(parent)?;
            if parent_matrix.determinant() == 0.0 {
                return Err(WorldError::SingularParent);
            }
            let inverse = parent_matrix.inverse();
            if !inverse.is_finite() {
                return Err(WorldError::SingularParent);
            }
            (
                inverse * matrix,
                self.world_rotation(parent)?.inverse() * rotation,
            )
        } else {
            (matrix, rotation)
        };
        crate::transform::decompose(local, local_rotation.normalize())
    }
}
