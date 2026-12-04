use super::{Extents, Renderer, ViewerError, Viewport, target};
#[cfg(target_os = "android")]
use std::sync::Arc;
#[cfg(target_os = "android")]
use winit::window::Window;

impl Renderer {
    #[cfg(target_os = "android")]
    pub(crate) fn detach_surface(&mut self) {
        let target::Execution::Surface(surface) = &mut self.execution else {
            unreachable!("only the windowed app detaches a surface");
        };
        surface.detach_surface();
        self.window = None;
        self.viewport = None;
    }

    #[cfg(target_os = "android")]
    pub(crate) fn attach_surface(&mut self, window: Arc<Window>) -> Result<(), ViewerError> {
        let target::Execution::Surface(surface) = &mut self.execution else {
            unreachable!("only the windowed app attaches a surface");
        };
        let size = window.inner_size();
        surface.attach_surface(window.clone())?;
        self.window = Some(window);
        self.resize([size.width, size.height])
    }

    pub(crate) fn surface_extent(&self) -> [u32; 2] {
        let target::Execution::Surface(surface) = &self.execution else {
            panic!("windowed renderer");
        };
        let configuration = surface.presenter.configuration();
        [configuration.width, configuration.height]
    }

    pub fn resize(&mut self, size: [u32; 2]) -> Result<(), ViewerError> {
        let extents = Extents::for_device(size, self.context.device())?;
        if let Some(extents) = extents {
            let [width, height] = self
                .presentation
                .scheduler
                .configuration()
                .frame
                .output_extent();
            self.presentation
                .resize(&self.context, Viewport { width, height }, extents.surface)?;
        }
        self.execution.resize(self.context.device(), size)?;
        self.viewport = extents.map(|extents| extents.surface);
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        Ok(())
    }
}
