//! Painter order and depth for component-based UI hit testing.
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, World, WorldError};
use std::collections::BTreeMap;

pub(crate) type CanvasOrders = BTreeMap<ObjectHandle, BTreeMap<ObjectHandle, i32>>;
type CanvasDrawKey = (i32, i32, Vec<ObjectHandle>);

impl World {
    /// Zero-based painter rank of the active root canvas, or -1 outside the draw order.
    /// Nested canvases share the root rank; renderer depth orders graphics within it.
    pub fn canvas_render_order(&self, handle: ComponentHandle) -> Result<i32, WorldError> {
        self.uncached_canvas_render_order(handle)
    }

    pub(super) fn uncached_canvas_render_order(
        &self,
        handle: ComponentHandle,
    ) -> Result<i32, WorldError> {
        let component = self.component(handle)?;
        let ComponentDesc::Canvas(canvas) = component.desc else {
            return Err(super::UiError::InvalidCanvas.into());
        };
        if !canvas.enabled || !self.active_in_hierarchy(component.object)? {
            return Ok(-1);
        }
        let Some((root, _)) = self.depth_canvases(component.object)? else {
            return Ok(-1);
        };
        let Some(key) = self.root_canvas_draw_key(root)? else {
            return Ok(-1);
        };
        let mut rank = 0i32;
        for candidate in self.published_components() {
            if !matches!(candidate.desc, ComponentDesc::Canvas(_)) || candidate.object == root {
                continue;
            }
            let Some(other) = self.root_canvas_draw_key(candidate.object)? else {
                continue;
            };
            if other < key {
                rank = rank.checked_add(1).ok_or(super::UiError::HierarchyLimit)?;
            }
        }
        Ok(rank)
    }

    fn root_canvas_draw_key(
        &self,
        object: ObjectHandle,
    ) -> Result<Option<CanvasDrawKey>, WorldError> {
        let parts = self.ui_parts_at(object)?;
        let Some(canvas) = parts.canvas else {
            return Ok(None);
        };
        if parts.rect.is_none()
            || !self.active_in_hierarchy(object)?
            || self.depth_canvases(object)? != Some((object, object))
            || !self.camera_canvas_visible(canvas.mode)?
        {
            return Ok(None);
        }
        // Layout uses the ancestry ordering to assign its hierarchy tie breaker.
        Ok(Some((
            canvas.sorting_layer,
            canvas.sorting_order,
            self.ancestry(object)?,
        )))
    }

    /// Absolute hierarchy order within the root canvas, and the same order relative to the
    /// nearest canvas. Geometry, alpha and culling are independent of a renderer's order.
    pub fn canvas_renderer_depths(
        &mut self,
        handle: ComponentHandle,
    ) -> Result<(i32, i32), WorldError> {
        let component = self.component(handle)?;
        if !matches!(component.desc, ComponentDesc::CanvasRenderer(_)) {
            return Err(super::UiError::InvalidCanvasRenderer.into());
        }
        let object = component.object;
        if !self.active_in_hierarchy(object)? || self.ui_parts_at(object)?.rect.is_none() {
            return Ok((-1, -1));
        }
        let Some((root, nearest)) = self.depth_canvases(object)? else {
            return Ok((-1, -1));
        };
        if let Some(order) = self.ui_canvas_orders.get(&root) {
            return Ok((order[&object], order[&object] - order[&nearest]));
        }
        #[cfg(test)]
        super::extraction_tests::count(super::extraction_tests::Work::Topology, Some(root));
        let order: BTreeMap<_, _> = self.subtree(root)?.into_iter().zip(0..).collect();
        let absolute = order[&object];
        let relative = absolute - order[&nearest];
        self.ui_canvas_orders.insert(root, order);
        Ok((absolute, relative))
    }

    #[cfg(test)]
    pub(super) fn uncached_canvas_renderer_depths(
        &self,
        handle: ComponentHandle,
    ) -> Result<(i32, i32), WorldError> {
        let component = self.component(handle)?;
        if !matches!(component.desc, ComponentDesc::CanvasRenderer(_)) {
            return Err(super::UiError::InvalidCanvasRenderer.into());
        }
        let object = component.object;
        if !self.active_in_hierarchy(object)? || self.ui_parts_at(object)?.rect.is_none() {
            return Ok((-1, -1));
        }
        let Some((root, nearest)) = self.depth_canvases(object)? else {
            return Ok((-1, -1));
        };
        let nodes = self.subtree(root)?;
        let ordinal =
            |object| i32::try_from(nodes.iter().position(|&node| node == object).unwrap()).unwrap();
        let absolute = ordinal(object);
        Ok((absolute, absolute - ordinal(nearest)))
    }

    fn depth_canvases(
        &self,
        object: ObjectHandle,
    ) -> Result<Option<(ObjectHandle, ObjectHandle)>, WorldError> {
        let mut nearest = None;
        let mut root = None;
        let mut current = Some(object);
        while let Some(node) = current {
            if let Some(canvas) = self.ui_parts_at(node)?.canvas {
                if !canvas.enabled {
                    return Ok(None);
                }
                root = Some(node);
                nearest.get_or_insert(node);
            }
            current = self.parent(node)?;
        }
        Ok(root.zip(nearest))
    }
}
