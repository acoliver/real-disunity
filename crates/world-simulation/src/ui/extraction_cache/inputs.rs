use super::{
    CONTEXT, CanvasOrders, ClickKey, Dependencies, GROUPS, LAYOUT, Partition, RANK, ROWS, Reverse,
    TOPOLOGY, raw_order,
};
use crate::graphics::{MaterialId, ShaderId};
use crate::presentation::Camera;
use crate::ui::{FontBook, contribution::clip::ClipContext};
use crate::{ComponentDesc, ComponentKind, ComponentSnapshot};
use crate::{ComponentHandle, ObjectHandle, World, WorldError};
use std::collections::BTreeSet;

impl World {
    fn ui_has(&self, object: ObjectHandle, predicate: impl Fn(ComponentKind) -> bool) -> bool {
        self.live_object(object).is_ok_and(|node| {
            node.components.iter().any(|handle| {
                self.components
                    .get(handle.0)
                    .is_some_and(|c| predicate(c.desc.kind()))
            })
        })
    }

    fn ui_has_canvas(&self, object: ObjectHandle) -> bool {
        self.ui_has(object, |kind| kind == ComponentKind::Canvas)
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

    pub(crate) fn ui_node_changed(&mut self, object: ObjectHandle, flags: u8) {
        let roots = self.ui_canvas_orders.ancestors.get(&object).cloned();
        for root in roots.into_iter().flatten() {
            self.ui_canvas_orders.mark(root, flags | RANK);
        }
        if let Some(root) = self.ui_partition_key(object) {
            self.ui_canvas_orders.mark(root, flags | RANK);
        }
    }

    pub(crate) fn ui_hierarchy_changed(
        &mut self,
        object: ObjectHandle,
        previous: Option<ObjectHandle>,
    ) {
        let before = previous.and_then(|parent| self.ui_storage_root(parent));
        let after = self.ui_storage_root(object);
        if let Some(root) = before {
            self.ui_canvas_orders.mark(root, TOPOLOGY | RANK);
        }
        self.ui_node_changed(object, TOPOLOGY);
        if before != after
            || (before.is_none() && self.ui_canvas_orders.ancestors.contains_key(&object))
        {
            self.ui_canvas_orders.discover.insert(object);
        }
    }

    pub(crate) fn ui_component_changed(&mut self, handle: ComponentHandle, presence: bool) {
        let Some(component) = self.components.get(handle.0) else {
            return;
        };
        let object = component.object;
        let flags = match component.desc.kind() {
            ComponentKind::Canvas if presence => TOPOLOGY,
            ComponentKind::Canvas => CONTEXT,
            ComponentKind::Camera => {
                for root in self
                    .ui_canvas_orders
                    .cameras
                    .get(&handle)
                    .cloned()
                    .into_iter()
                    .flatten()
                {
                    self.ui_canvas_orders.mark(root, LAYOUT | RANK);
                }
                LAYOUT
            }
            ComponentKind::Transform | ComponentKind::RectTransform => LAYOUT,
            ComponentKind::CanvasGroup => GROUPS,
            ComponentKind::CanvasRenderer => ROWS | 8,
            ComponentKind::Text => ROWS,
            _ => return,
        };
        self.ui_node_changed(object, flags);
        if presence
            && matches!(
                self.component(handle).map(|c| c.desc.kind()),
                Ok(ComponentKind::Canvas)
            )
        {
            self.ui_canvas_orders.discover.insert(object);
        }
    }

    pub(crate) fn ui_material_changed(&mut self, material: MaterialId) {
        for root in self
            .ui_canvas_orders
            .materials
            .get(&material)
            .cloned()
            .into_iter()
            .flatten()
        {
            self.ui_canvas_orders.mark(root, ROWS);
        }
    }

    pub(crate) fn ui_shader_changed(&mut self, shader: ShaderId) {
        for root in self
            .ui_canvas_orders
            .shaders
            .get(&shader)
            .cloned()
            .into_iter()
            .flatten()
        {
            self.ui_canvas_orders.mark(root, ROWS);
        }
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
                self.mark(root, TOPOLOGY | RANK);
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
                self.mark(node, TOPOLOGY | RANK);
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
        remove(&mut self.materials, &deps.materials, root);
        remove(&mut self.shaders, &deps.shaders, root);
    }

    pub(super) fn add_dependencies(&mut self, root: ObjectHandle, deps: &Dependencies) {
        add(&mut self.ancestors, &deps.ancestors, root);
        add(&mut self.cameras, &deps.cameras, root);
        add(&mut self.materials, &deps.materials, root);
        add(&mut self.shaders, &deps.shaders, root);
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

pub(super) fn click_keys(world: &World, root: ObjectHandle) -> Result<Vec<ClickKey>, WorldError> {
    if !world.ui_has_canvas(root) {
        return Ok(vec![]);
    }
    // Pending Canvas components can expose an otherwise nested click root.
    let nodes = if world.ui_parts_at(root)?.canvas.is_some() {
        vec![root]
    } else {
        world.subtree(root)?
    };
    let mut keys = Vec::new();
    for node in nodes {
        if world.is_unpublished(node) {
            continue;
        }
        // The old rank scan contributes once per published slot, even while a replacement
        // coexists with a retiring Canvas on the same object.
        for &handle in &world.live_object(node)?.components {
            if matches!(world.component(handle)?.desc, ComponentDesc::Canvas(_)) {
                keys.push(ClickKey {
                    handle,
                    key: world.root_canvas_draw_key(node),
                });
            }
        }
    }
    Ok(keys)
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
        world: &World,
        fonts: &FontBook,
        viewport: [u32; 2],
        camera: Option<&Camera>,
        root: ObjectHandle,
        flags: u8,
    ) -> Result<(), WorldError> {
        let cold = self.path.is_empty();
        if self.nodes.is_empty() || flags & 16 != 0 {
            self.build_topology(world, root)?;
        }
        self.path = world.ancestry(root)?;
        self.legacy_order = !world.is_unpublished(self.path[0]);
        if cold || flags & RANK != 0 {
            self.keys = click_keys(world, root)?;
        }
        let components = world.owned_components(&self.nodes);
        let components: Vec<_> = components
            .into_iter()
            .filter_map(|handle| world.components.get(handle.0))
            .collect();
        if cold || flags & 4 != 0 {
            self.build_groups(world, &components);
        }
        if cold || flags & 8 != 0 {
            self.build_clips(world, &components);
        }
        if cold || flags & 2 != 0 {
            self.layout = Some(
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
                    }),
            );
            self.layout_dependencies(world, &components);
        }
        if let Some(Ok(layout)) = &self.layout {
            let published: Vec<_> = components
                .iter()
                .copied()
                .filter(|c| !world.is_unpublished(c.object))
                .collect();
            #[cfg(test)]
            crate::ui::extraction_tests::count(crate::ui::extraction_tests::Work::Rows, Some(root));
            self.rows = super::super::contribution::partition_rows(
                world,
                fonts,
                layout,
                &self.groups,
                self.clips.as_ref().expect("clip context"),
                &published,
                camera,
            );
            self.uses_mask = layout
                .rects
                .iter()
                .any(|rect| rect.mode != crate::ui::CanvasMode::ScreenSpaceOverlay);
            self.material_dependencies(world, &published);
        }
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
            .filter_map(|handle| world.components.get(handle.0));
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
        self.dependencies.ancestors = self.path.iter().copied().collect();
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

    fn material_dependencies(&mut self, world: &World, components: &[&ComponentSnapshot]) {
        self.dependencies.materials.clear();
        self.dependencies.shaders.clear();
        for c in components {
            if let ComponentDesc::CanvasRenderer(renderer) = &c.desc
                && let Some(id) = renderer.world_material
            {
                self.dependencies.materials.insert(id);
                if let Ok(material) = world.material(id) {
                    self.dependencies.shaders.insert(material.shader);
                }
            }
        }
    }
}
