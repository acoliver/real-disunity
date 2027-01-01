use super::{CanvasOrders, Cause, Dependencies, LAYOUT, Partition, Reverse, TOPOLOGY, raw_order};
use crate::presentation::Camera;
use crate::ui::{FontBook, contribution::clip::ClipContext};
use crate::{ComponentDesc, ComponentKind, ComponentSnapshot};
use crate::{ObjectHandle, World, WorldError};
use std::collections::BTreeSet;

pub(super) struct RefreshInputs<'a> {
    pub(super) world: &'a World,
    pub(super) fonts: &'a FontBook,
    pub(super) viewport: [u32; 2],
    pub(super) camera: Option<&'a Camera>,
}

impl World {
    pub(super) fn ui_has(
        &self,
        object: ObjectHandle,
        predicate: impl Fn(ComponentKind) -> bool,
    ) -> bool {
        self.live_object(object).is_ok_and(|node| {
            node.components.iter().any(|handle| {
                self.component_store()
                    .get(handle.0)
                    .is_some_and(|c| predicate(c.desc.kind()))
            })
        })
    }

    pub(super) fn ui_has_canvas(&self, object: ObjectHandle) -> bool {
        self.ui_has(object, |kind| kind == ComponentKind::Canvas)
    }

    pub(super) fn ui_partition_handles(&self) -> BTreeSet<ObjectHandle> {
        self.component_store()
            .iter(self.identity)
            .filter_map(|(_, component)| {
                matches!(
                    component.desc.kind(),
                    ComponentKind::Canvas | ComponentKind::RectTransform | ComponentKind::Text
                )
                .then_some(component.object)
            })
            .filter(|&object| self.ui_is_partition(object))
            .collect()
    }

    // Storage membership is independent of the different pending/publication filters used by
    // layout, rendering and depth. Keeping a pending canvas here preserves its draw ancestry.
    fn ui_storage_root(&self, object: ObjectHandle) -> Option<ObjectHandle> {
        let mut root = None;
        let mut current = Some(object);
        while let Some(node) = current {
            if self.ui_has_canvas(node) {
                root = Some(node);
            }
            current = self.parent(node).ok().flatten();
        }
        root
    }

    pub(in crate::ui) fn ui_partition_key(&self, object: ObjectHandle) -> Option<ObjectHandle> {
        self.ui_storage_root(object).or_else(|| {
            self.ui_has(object, |kind| {
                matches!(kind, ComponentKind::RectTransform | ComponentKind::Text)
            })
            .then_some(object)
        })
    }

    pub(in crate::ui) fn ui_is_partition(&self, object: ObjectHandle) -> bool {
        self.ui_partition_key(object) == Some(object)
    }
}

impl CanvasOrders {
    pub(super) fn discover(&mut self, world: &World) -> Result<(), WorldError> {
        for node in std::mem::take(&mut self.discover) {
            if !world.object_alive(node) {
                continue;
            }
            let root = world.ui_storage_root(node);
            if let Some(root) = root.filter(|root| !self.partitions.contains_key(root)) {
                self.mark_cause(root, TOPOLOGY, Cause::Discovery);
            }
            // Existing ancestor dependencies identify partitions that were swallowed by a
            // canvas. Walk the new partition boundary to discover newly exposed canvases/rects.
            if root.is_none() {
                self.discover_exposed(world, node)?;
            }
        }
        for &root in self.dirty.keys() {
            if world.ui_is_partition(root) {
                self.partitions.entry(root).or_default();
            }
        }
        Ok(())
    }

    fn discover_exposed(&mut self, world: &World, node: ObjectHandle) -> Result<(), WorldError> {
        let mut pending = vec![node];
        while let Some(node) = pending.pop() {
            if world.ui_is_partition(node) {
                self.mark_cause(node, TOPOLOGY, Cause::Discovery);
            }
            if !world.ui_has_canvas(node) {
                pending.extend(world.children(node)?);
            }
        }
        Ok(())
    }

    pub(super) fn remove_dependencies(&mut self, root: ObjectHandle, deps: &Dependencies) {
        remove(&mut self.ancestors, &deps.ancestors, root);
        remove(&mut self.cameras, &deps.cameras, root);
    }

    pub(super) fn add_dependencies(&mut self, root: ObjectHandle, deps: &Dependencies) {
        add(&mut self.ancestors, &deps.ancestors, root);
        add(&mut self.cameras, &deps.cameras, root);
    }
}

fn remove<K: Copy + Ord>(index: &mut Reverse<K>, keys: &BTreeSet<K>, root: ObjectHandle) {
    for key in keys {
        if let Some(roots) = index.get_mut(key) {
            roots.remove(&root);
            if roots.is_empty() {
                index.remove(key);
            }
        }
    }
}

fn add<K: Copy + Ord>(index: &mut Reverse<K>, keys: &BTreeSet<K>, root: ObjectHandle) {
    for &key in keys {
        index.entry(key).or_default().insert(root);
    }
}

impl Partition {
    pub(super) fn build_topology(
        &mut self,
        world: &World,
        root: ObjectHandle,
    ) -> Result<(), WorldError> {
        #[cfg(test)]
        crate::ui::extraction_tests::count(crate::ui::extraction_tests::Work::Topology, Some(root));
        self.nodes = if world.ui_has_canvas(root) {
            world.subtree(root)?
        } else {
            vec![root]
        };
        self.preorder = raw_order(&self.nodes);
        Ok(())
    }

    pub(super) fn refresh(
        &mut self,
        inputs: &RefreshInputs<'_>,
        root: ObjectHandle,
        flags: u8,
        edited: &BTreeSet<ObjectHandle>,
        mut parts: Option<&mut super::RefreshTimes>,
    ) -> Result<(), WorldError> {
        let layout_time = parts.as_deref_mut().map(|parts| &mut parts.layout);
        let rows_time = parts.as_deref_mut().map(|parts| &mut parts.rows);
        let RefreshInputs {
            world, viewport, ..
        } = *inputs;
        let cold = self.path.is_empty();
        if self.nodes.is_empty() || flags & 16 != 0 {
            self.build_topology(world, root)?;
        }
        let ancestry_time = parts.as_deref_mut().map(|parts| &mut parts.ancestry);
        self.path = super::timed(ancestry_time, || world.ancestry(root))?;
        self.legacy_order = !world.is_unpublished(self.path[0]);
        let owned_components_time = parts
            .as_deref_mut()
            .map(|parts| &mut parts.owned_components);
        let components = super::timed(owned_components_time, || {
            world
                .owned_components(&self.nodes)
                .into_iter()
                .filter_map(|handle| world.component_store().get(handle.0))
                .collect::<Vec<_>>()
        });
        if cold || flags & 4 != 0 {
            self.build_groups(world, &components);
        }
        if cold || flags & 8 != 0 || self.clips.is_none() {
            self.build_clips(world, &components);
        } else {
            let refresh_clips_time = parts
                .as_deref_mut()
                .map(|parts| &mut parts.refresh_clips);
            super::timed(refresh_clips_time, || self.refresh_clips(world, edited));
        }
        let mut previous = None;
        if cold || flags & 2 != 0 {
            previous = self.layout.take();
            self.layout = Some(super::timed(layout_time, || {
                world
                    .layout_partition(root, viewport.into(), &self.nodes)
                    .map(|mut layout| {
                        layout
                            .rects
                            .sort_unstable_by_key(|rect| self.preorder[&rect.object]);
                        for (order, rect) in layout.rects.iter_mut().enumerate() {
                            rect.hierarchy_order = order;
                        }
                        layout
                    })
            }));
            let layout_dependencies_time = parts
                .as_deref_mut()
                .map(|parts| &mut parts.layout_dependencies);
            super::timed(layout_dependencies_time, || {
                self.layout_dependencies(world, &components)
            });
        }
        super::timed(rows_time, || {
            let stale = (!cold && flags == LAYOUT)
                .then(|| self.stale_objects(previous.as_ref(), edited))
                .flatten();
            self.build_rows(inputs, &components, stale.as_ref());
        });
        let drop_previous_layout_time = parts
            .as_deref_mut()
            .map(|parts| &mut parts.drop_previous_layout);
        super::timed(drop_previous_layout_time, || drop(previous));
        let uses_mask_time = parts.as_deref_mut().map(|parts| &mut parts.uses_mask);
        super::timed(uses_mask_time, || {
            if let Some(Ok(layout)) = &self.layout {
                self.uses_mask = layout
                    .rects
                    .iter()
                    .any(|rect| rect.mode != crate::ui::CanvasMode::ScreenSpaceOverlay);
            }
        });
        Ok(())
    }

    fn build_groups(&mut self, world: &World, components: &[&ComponentSnapshot]) {
        #[cfg(test)]
        crate::ui::extraction_tests::count(
            crate::ui::extraction_tests::Work::Groups,
            self.path.last().copied(),
        );
        let mut ancestors = world.owned_components(&self.path[..self.path.len() - 1]);
        ancestors.sort_unstable();
        let ancestors = ancestors
            .into_iter()
            .filter_map(|handle| world.component_store().get(handle.0));
        self.groups = crate::ui::group::collect_groups(
            components
                .iter()
                .copied()
                .chain(ancestors)
                .filter(|c| !world.is_unpublished(c.object)),
        );
    }

    fn build_clips(&mut self, world: &World, components: &[&ComponentSnapshot]) {
        #[cfg(test)]
        crate::ui::extraction_tests::count(
            crate::ui::extraction_tests::Work::Roots,
            self.path.last().copied(),
        );
        let published = || {
            components
                .iter()
                .copied()
                .filter(|c| !world.is_unpublished(c.object))
        };
        let canvases = published()
            .filter_map(|c| matches!(c.desc, ComponentDesc::Canvas(_)).then_some(c.object))
            .collect();
        self.clips = Some(ClipContext::from_parts(
            published(),
            crate::ui::graphics::canvas_roots(world, &canvases),
        ));
    }

    fn layout_dependencies(&mut self, world: &World, components: &[&ComponentSnapshot]) {
        self.dependencies.ancestors = self.path.iter().chain(&self.nodes).copied().collect();
        self.dependencies.cameras.clear();
        for component in components {
            let ComponentDesc::Canvas(crate::ui::Canvas {
                mode: crate::ui::CanvasMode::ScreenSpaceCamera { camera, .. },
                ..
            }) = component.desc
            else {
                continue;
            };
            self.dependencies.cameras.insert(camera);
            if let Ok(c) = world.component(camera)
                && let Ok(chain) = world.ancestry(c.object)
            {
                self.dependencies.ancestors.extend(chain);
            }
        }
    }
}
