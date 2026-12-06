//! Shared placement for extracted mesh and sprite renderers.

use glam::Mat4;

#[cfg(feature = "ui")]
use crate::ui::world_graphics::WorldGraphics;
use crate::{MeshRenderer, ObjectHandle, RendererKind, World, WorldError};

/// World-canvas descendants follow the anchor-resolved hierarchy even when drawn by
/// ordinary renderers. This changes placement only, without inheriting canvas draw rules.
pub(crate) fn object(
    #[cfg(feature = "ui")] canvas: &mut WorldGraphics,
    world: &World,
    object: ObjectHandle,
) -> Result<Mat4, WorldError> {
    #[cfg(feature = "ui")]
    if let Some(matrix) = canvas.anchored_world_matrix(world, object)? {
        return Ok(matrix);
    }
    world.presented_matrix(object)
}

/// An ordinary mesh is in its object's space. A skin in bind pose instead uses the root
/// bone's matrix times its bind pose. Without a live root the skin has no placement.
pub(crate) fn mesh(
    #[cfg(feature = "ui")] canvas: &mut WorldGraphics,
    world: &World,
    handle: ObjectHandle,
    renderer: &MeshRenderer,
) -> Result<Option<Mat4>, WorldError> {
    if renderer.kind != RendererKind::Skinned {
        return object(
            #[cfg(feature = "ui")]
            canvas,
            world,
            handle,
        )
        .map(Some);
    }
    Ok(renderer.skin.root.and_then(|root| {
        let bone = world.presented_matrix(root.bone).ok()?;
        Some(bone * Mat4::from_cols_array(&root.bind_pose))
    }))
}
