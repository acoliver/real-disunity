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

/// The last window size refused for memory, kept until a resize succeeds or a newer size arrives.
#[derive(Default)]
pub(super) struct ResizeState {
    refused: Option<[u32; 2]>,
}

impl ResizeState {
    pub(super) fn resize(
        &mut self,
        content: &mut dyn Content,
        size: [u32; 2],
    ) -> Result<(), ViewerError> {
        self.refused = None;
        self.attempt(content, size)
    }

    /// Tries the refused size again. Returns whether it is still refused.
    pub(super) fn retry(&mut self, content: &mut dyn Content) -> Result<bool, ViewerError> {
        let Some(size) = self.refused else {
            return Ok(false);
        };
        self.attempt(content, size)?;
        Ok(self.refused.is_some())
    }

    fn attempt(&mut self, content: &mut dyn Content, size: [u32; 2]) -> Result<(), ViewerError> {
        match resize(content, size) {
            Ok(()) => {
                self.refused = None;
                Ok(())
            }
            Err(error) if error.capacity_refusal().is_some() => {
                self.refused = Some(size);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests;
