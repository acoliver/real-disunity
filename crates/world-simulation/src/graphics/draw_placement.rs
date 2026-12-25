//! Shared placement for extracted mesh and sprite renderers.

use glam::Mat4;
use rustc_hash::FxHashMap;

#[cfg(feature = "ui")]
use crate::ComponentSnapshot;
#[cfg(feature = "ui")]
use crate::graphics::RendererView;
#[cfg(feature = "ui")]
use crate::ui::{CanvasRenderer, world_graphics::WorldGraphics};
use crate::{DrawSortKey, MeshRenderer, ObjectHandle, RendererKind, World, WorldError};

/// Placement cache scoped to one extraction, so layout edits are visible on the next take.
pub(crate) struct DrawPlacement {
    #[cfg(feature = "ui")]
    pub(super) canvas: WorldGraphics,
    links: FxHashMap<ObjectHandle, TransformLink>,
}

#[derive(Clone, Copy)]
struct TransformLink {
    local: Mat4,
    parent: Option<ObjectHandle>,
}

impl DrawPlacement {
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(feature = "ui")]
            canvas: WorldGraphics::default(),
            links: FxHashMap::default(),
        }
    }

    /// World-canvas descendants follow the anchor-resolved hierarchy even when drawn by
    /// ordinary renderers. This changes placement only, without inheriting canvas draw rules.
    pub(crate) fn object(
        &mut self,
        world: &World,
        object: ObjectHandle,
    ) -> Result<Mat4, WorldError> {
        #[cfg(feature = "ui")]
        if let Some(matrix) = self.canvas.anchored_world_matrix(world, object)? {
            return Ok(matrix);
        }
        self.presented(world, object)
    }

    /// The sort key of a renderer on `object` with its own `(layer, order)`, and the place of the
    /// object whose group it sorts with.
    pub(super) fn sorting(
        &mut self,
        world: &World,
        object: ObjectHandle,
        (layer, order): (i32, i32),
    ) -> Result<(DrawSortKey, Option<[f32; 3]>), WorldError> {
        let (key, holder) = world.grouped_sort_key(object, layer, order)?;
        Ok((key, self.group_origin(world, holder)?))
    }

    fn group_origin(
        &mut self,
        world: &World,
        holder: Option<ObjectHandle>,
    ) -> Result<Option<[f32; 3]>, WorldError> {
        let matrix = holder.map(|holder| self.object(world, holder));
        Ok(matrix
            .transpose()?
            .map(|matrix| matrix.w_axis.truncate().to_array()))
    }

    /// The view of a canvas leaf. Its group object may be above the canvas, so it is placed here
    /// like any other object.
    #[cfg(feature = "ui")]
    pub(super) fn canvas_view(
        &mut self,
        world: &World,
        component: &ComponentSnapshot,
        renderer: &CanvasRenderer,
    ) -> Result<Option<RendererView>, WorldError> {
        let Some((view, holder)) = self.canvas.view(world, component, renderer)? else {
            return Ok(None);
        };
        Ok(Some(RendererView {
            group_origin: self.group_origin(world, holder)?,
            ..view
        }))
    }

    fn presented(&mut self, world: &World, object: ObjectHandle) -> Result<Mat4, WorldError> {
        if world.has_step_poses() {
            return world.presented_matrix(object);
        }
        // Keep the leaf-to-root multiplication order of World::world_matrix.
        let mut matrix = Mat4::IDENTITY;
        let mut current = Some(object);
        while let Some(node) = current {
            use std::collections::hash_map::Entry;
            let link = match self.links.entry(node) {
                Entry::Occupied(entry) => *entry.get(),
                Entry::Vacant(entry) => *entry.insert(TransformLink {
                    local: world.local_transform(node)?.matrix(),
                    parent: world.parent(node)?,
                }),
            };
            matrix = link.local * matrix;
            current = link.parent;
        }
        Ok(matrix)
    }

    /// An ordinary mesh is in its object's space. A skin in bind pose instead uses the root
    /// bone's matrix times its bind pose. Without a live root the skin has no placement.
    pub(crate) fn mesh(
        &mut self,
        world: &World,
        object: ObjectHandle,
        renderer: &MeshRenderer,
    ) -> Result<Option<Mat4>, WorldError> {
        if renderer.kind != RendererKind::Skinned {
            return self.object(world, object).map(Some);
        }
        Ok(renderer.skin.root.and_then(|root| {
            let bone = self.presented(world, root.bone).ok()?;
            Some(bone * Mat4::from_cols_array(&root.bind_pose))
        }))
    }
}
