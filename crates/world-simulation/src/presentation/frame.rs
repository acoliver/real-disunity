//! Extracts the native picture and its UI, meshes, and lights from one world observation.
use super::camera_data::presented_render_shadows_in;
use super::extraction::{ScreenCamera, WorldRenderPlan, extract_world_in};
use super::light_views::{LightView, extract_lights};
use super::mesh_objects::{MeshObject, extract_mesh_objects_in};
use crate::ui::contribution::{UiRenderPlan, extract_ui_in};
use crate::ui::graphics::extract_graphics_in;
use crate::ui::{FontBook, UiGraphic};
use crate::{World, WorldError};

/// Native contributions for a single frame, before host-side composition.
pub struct PresentationFrame {
    pub plan: WorldRenderPlan,
    pub ui: UiRenderPlan,
    pub graphics: Vec<UiGraphic>,
    pub mesh_objects: Vec<MeshObject>,
    pub lights: Vec<LightView>,
    pub render_shadows: Option<bool>,
}

/// Extracts all contributions with the same screen camera and viewport.
pub fn extract_frame(
    world: &World,
    fonts: &FontBook,
    viewport: [u32; 2],
) -> Result<PresentationFrame, WorldError> {
    let screen = ScreenCamera::new(world);
    let plan = extract_world_in(&screen, viewport)?;
    let ui = extract_ui_in(&screen, fonts, viewport)?;
    let graphics = extract_graphics_in(&screen, &ui.layout)?;
    let lights = extract_lights(world)?;
    let render_shadows = presented_render_shadows_in(&screen)?;
    Ok(PresentationFrame {
        plan,
        ui,
        graphics,
        mesh_objects: extract_mesh_objects_in(&screen)?,
        lights,
        render_shadows,
    })
}

#[cfg(test)]
#[path = "frame_tests.rs"]
mod tests;
