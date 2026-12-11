//! Extracts the native picture and its UI, meshes, and lights from one world observation.
use super::camera_data::presented_render_shadows_in;
use super::extraction::{ScreenCamera, WorldRenderPlan, extract_world_in};
use super::light_views::{LightView, extract_lights};
use super::mesh_objects::{MeshObject, extract_mesh_objects_in};
use crate::ui::{FontBook, PreparedUi};
use crate::{World, WorldError};
use std::sync::Arc;

/// Native contributions for a single frame, before host-side composition.
pub struct PresentationFrame {
    pub plan: WorldRenderPlan,
    pub ui: Arc<PreparedUi>,
    pub mesh_objects: Vec<MeshObject>,
    pub lights: Vec<LightView>,
    pub render_shadows: Option<bool>,
}

/// Extracts all contributions with the same screen camera and viewport.
pub fn extract_frame(
    world: &mut World,
    fonts: &FontBook,
    viewport: [u32; 2],
) -> Result<PresentationFrame, WorldError> {
    world.with_ui_orders(|world, orders| {
        let screen = ScreenCamera::new(world);
        let plan = extract_world_in(&screen, viewport)?;
        let ui = orders.prepare(
            world,
            fonts,
            viewport,
            screen.selected()?.map(|selected| selected.camera),
        )?;
        Ok(PresentationFrame {
            plan,
            ui,
            mesh_objects: extract_mesh_objects_in(&screen)?,
            lights: extract_lights(world)?,
            render_shadows: presented_render_shadows_in(&screen)?,
        })
    })
}

/// Prepares just the UI with the same screen camera selection [`extract_frame`] uses, for a
/// frame whose world picture the host already holds.
#[cfg(feature = "ui")]
pub fn extract_ui_frame(
    world: &mut World,
    fonts: &FontBook,
    viewport: [u32; 2],
) -> Result<Arc<PreparedUi>, WorldError> {
    world.with_ui_orders(|world, orders| {
        let screen = ScreenCamera::new(world);
        orders.prepare(
            world,
            fonts,
            viewport,
            screen.selected()?.map(|selected| selected.camera),
        )
    })
}

#[cfg(test)]
#[path = "frame_tests.rs"]
mod tests;
