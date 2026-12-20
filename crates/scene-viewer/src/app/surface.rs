use super::{Content, ViewerError};
#[cfg(target_os = "android")]
use std::sync::Arc;
#[cfg(target_os = "android")]
use winit::window::Window;
use worldrunner_render_scene::Viewport;

/// The native surface as main sees it. Its size and viewport are read without waiting for the
/// render thread; changing it goes through the session, which calls the thread.
pub(crate) trait Surface {
    fn extent(&self) -> [u32; 2];
    fn viewport(&self) -> Option<Viewport>;
    fn resize(&mut self, size: [u32; 2]) -> Result<(), ViewerError>;
    /// Whether a frame may start now: the flight has a free slot and the render thread has room.
    fn frame_slot_free(&self) -> bool;
    #[cfg(target_os = "android")]
    fn detach_surface(&mut self) -> Result<(), ViewerError>;
    #[cfg(target_os = "android")]
    fn attach_surface(&mut self, window: Arc<Window>) -> Result<(), ViewerError>;
}

/// Tells the content the surface's extent after the surface changed.
pub(super) fn notify(content: &mut dyn Content) {
    if let Some(extent) = content.surface().map(|surface| surface.extent()) {
        content.surface_size(extent);
    }
}

pub(super) fn resize(content: &mut dyn Content, size: [u32; 2]) -> Result<(), ViewerError> {
    let Some(surface) = content.surface() else {
        return Ok(());
    };
    surface.resize(size)?;
    notify(content);
    Ok(())
}

#[cfg(test)]
mod tests;
