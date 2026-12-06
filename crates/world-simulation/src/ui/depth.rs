//! Painter depth for component-based UI hit testing.
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, World, WorldError};
use std::collections::BTreeMap;

pub(crate) type CanvasOrders = BTreeMap<ObjectHandle, BTreeMap<ObjectHandle, i32>>;

impl World {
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
        let order: BTreeMap<_, _> = self.subtree(root)?.into_iter().zip(0..).collect();
        let absolute = order[&object];
        let relative = absolute - order[&nearest];
        self.ui_canvas_orders.insert(root, order);
        Ok((absolute, relative))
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
