//! Which captured renderers an edit to an object can alter.
//!
//! A view reads the placement of its renderer's object and, for a skinned mesh, of its root bone,
//! and a placement depends on every ancestor. The links are the part of the object tree that
//! holds those objects, so a merge edits the chains that changed and leaves the others.
use rustc_hash::{FxHashMap, FxHashSet};

use crate::presentation_revisions::PresentationChange;
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, PresentationKind, World};

#[derive(Clone, Default, PartialEq, Eq)]
struct LinkedObject {
    parent: Option<ObjectHandle>,
    children: FxHashSet<ObjectHandle>,
    /// The renderers anchored on this object itself.
    renderers: FxHashSet<ComponentHandle>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct RendererLinks {
    objects: FxHashMap<ObjectHandle, LinkedObject>,
    /// The objects each renderer is anchored on: its own, then its skin root's bone.
    anchors: FxHashMap<ComponentHandle, Vec<ObjectHandle>>,
    /// All captured canvas leaves, including ones without a representable view.
    pub(super) canvas: FxHashSet<ComponentHandle>,
}

/// The renderers at or below the objects one update names.
#[derive(Default)]
pub(super) struct Below {
    pub(super) renderers: FxHashSet<ComponentHandle>,
    /// The linked objects walked so far, each with everything below it.
    walked: FxHashSet<ObjectHandle>,
}

impl RendererLinks {
    pub(super) fn read(world: &World, handles: impl Iterator<Item = ComponentHandle>) -> Self {
        let mut links = Self::default();
        for handle in handles {
            links.set_anchors(world, handle);
        }
        links
    }

    /// Anchors `handle` where the world has it now. A component that no longer exists gets none.
    pub(super) fn set_anchors(&mut self, world: &World, handle: ComponentHandle) {
        self.remove_renderer(handle);
        let Ok(component) = world.component(handle) else {
            return;
        };
        #[cfg(feature = "ui")]
        if matches!(component.desc, ComponentDesc::CanvasRenderer(_)) {
            self.canvas.insert(handle);
        }
        self.anchor(world, handle, component.object);
        if let ComponentDesc::MeshRenderer(renderer) = &component.desc
            && let Some(root) = renderer.skin.root
        {
            self.anchor(world, handle, root.bone);
        }
    }

    fn anchor(&mut self, world: &World, handle: ComponentHandle, object: ObjectHandle) {
        self.link(world, object);
        if let Some(linked) = self.objects.get_mut(&object) {
            linked.renderers.insert(handle);
        }
        self.anchors.entry(handle).or_default().push(object);
    }

    /// Links `object` and its ancestors up to the first one that is linked already.
    fn link(&mut self, world: &World, object: ObjectHandle) {
        let mut child = None;
        let mut node = Some(object);
        while let Some(current) = node {
            #[cfg(test)]
            super::renderers::LINK_VISITS.with(|visits| visits.set(visits.get() + 1));
            let known = self.objects.contains_key(&current);
            self.objects.entry(current).or_default();
            if let Some(child) = child {
                self.attach(child, current);
            }
            if known {
                return;
            }
            child = Some(current);
            node = world.parent(current).ok().flatten();
        }
    }

    fn attach(&mut self, child: ObjectHandle, parent: ObjectHandle) {
        if let Some(linked) = self.objects.get_mut(&child) {
            linked.parent = Some(parent);
        }
        if let Some(linked) = self.objects.get_mut(&parent) {
            linked.children.insert(child);
        }
    }

    pub(super) fn remove_renderer(&mut self, handle: ComponentHandle) {
        self.canvas.remove(&handle);
        for object in self.anchors.remove(&handle).unwrap_or_default() {
            if let Some(linked) = self.objects.get_mut(&object) {
                linked.renderers.remove(&handle);
            }
            self.prune(object);
        }
    }

    /// Unlinks `object` and then its ancestors while they lead to no renderer.
    fn prune(&mut self, object: ObjectHandle) {
        let mut node = Some(object);
        while let Some(current) = node {
            let Some(linked) = self.objects.get(&current) else {
                return;
            };
            if !linked.renderers.is_empty() || !linked.children.is_empty() {
                return;
            }
            node = linked.parent;
            self.objects.remove(&current);
            if let Some(parent) = node.and_then(|parent| self.objects.get_mut(&parent)) {
                parent.children.remove(&current);
            }
        }
    }

    /// Moves the linked objects that `changes` names under their current parents. All are
    /// detached first: two objects that swapped places would otherwise form a cycle.
    pub(super) fn reparent(&mut self, world: &World, changes: &[PresentationChange]) {
        let moved: Vec<_> = changes
            .iter()
            .filter(|change| change.kind == PresentationKind::Hierarchy)
            .map(|change| change.object)
            .filter(|object| self.objects.contains_key(object))
            .collect();
        let mut former = Vec::new();
        for object in &moved {
            let parent = self
                .objects
                .get_mut(object)
                .and_then(|linked| linked.parent.take());
            if let Some(parent) = parent {
                former.push(parent);
                if let Some(linked) = self.objects.get_mut(&parent) {
                    linked.children.remove(object);
                }
            }
        }
        for &object in &moved {
            if let Some(parent) = world.parent(object).ok().flatten() {
                self.link(world, parent);
                self.attach(object, parent);
            }
        }
        for object in moved.into_iter().chain(former) {
            self.prune(object);
        }
    }

    /// Adds the renderers anchored on `object` or on a linked object below it. Objects that
    /// `found` has walked already are skipped.
    pub(super) fn add_below(&self, object: ObjectHandle, found: &mut Below) {
        let mut pending = vec![object];
        while let Some(object) = pending.pop() {
            let Some(linked) = self.objects.get(&object) else {
                continue;
            };
            if !found.walked.insert(object) {
                continue;
            }
            #[cfg(test)]
            super::renderers::BELOW_WALKS.with(|walks| walks.set(walks.get() + 1));
            found.renderers.extend(&linked.renderers);
            pending.extend(&linked.children);
        }
    }

    /// The renderers a placement, rect or render change may have altered, and those of them a
    /// render change named.
    pub(super) fn dirty(
        &self,
        changes: &[PresentationChange],
        revisions_changed: bool,
    ) -> (Below, Below) {
        let mut stale = Below::default();
        let mut restyled = Below::default();
        let mut invalidate_canvas = revisions_changed;
        for change in changes {
            invalidate_canvas |= change.deleted || change.kind != PresentationKind::Transform;
            match change.kind {
                PresentationKind::Transform | PresentationKind::Rect => {}
                PresentationKind::Render => self.add_below(change.object, &mut restyled),
                _ => continue,
            }
            self.add_below(change.object, &mut stale);
        }
        // Every captured leaf is linked to its object and all its ancestors. Only an
        // independent transform can leave the whole canvas untouched after an edit.
        if !self.canvas.is_empty()
            && (invalidate_canvas || !self.canvas.is_disjoint(&stale.renderers))
        {
            stale.renderers.extend(&self.canvas);
        }
        (stale, restyled)
    }

    /// Whether a hierarchy, activity or enabled change names an object a view reads: a captured
    /// renderer's object, an ancestor of one, or a skin root's chain.
    pub(super) fn layout_changed(&self, changes: &[PresentationChange]) -> bool {
        changes.iter().any(|change| {
            matches!(
                change.kind,
                PresentationKind::Hierarchy
                    | PresentationKind::Activity
                    | PresentationKind::Enabled
            ) && self.objects.contains_key(&change.object)
        })
    }
}
