use super::{Extents, Renderer, ViewerError, Viewport, target};

impl Renderer {
    #[cfg(target_os = "android")]
    pub(crate) fn detach_surface(&mut self) {
        let target::Execution::Surface(surface) = &mut self.execution else {
            unreachable!("only the windowed app detaches a surface");
        };
        surface.detach_surface();
        self.viewport = None;
    }

    /// Binds a surface main made for the window. The renderer cannot make one: a window's handle
    /// is only valid on the event loop.
    #[cfg(target_os = "android")]
    pub(crate) fn attach_surface(
        &mut self,
        surface: wgpu::Surface<'static>,
        size: [u32; 2],
    ) -> Result<(), ViewerError> {
        let target::Execution::Surface(execution) = &mut self.execution else {
            unreachable!("only the windowed app attaches a surface");
        };
        execution.attach_surface(surface)?;
        self.resize(size)
    }

    /// Whether the surface was lost and waits for main to hand over a replacement.
    pub(crate) fn surface_needed(&self) -> bool {
        self.execution.surface_needed()
    }

    /// Binds the replacement main made for a lost surface. Returns whether it was taken.
    pub(crate) fn replace_surface(
        &mut self,
        surface: wgpu::Surface<'static>,
    ) -> Result<bool, ViewerError> {
        let target::Execution::Surface(execution) = &mut self.execution else {
            unreachable!("only the windowed app replaces a surface");
        };
        execution.replace_surface(surface, &self.context)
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
        if extents.map(|extents| extents.surface) == self.viewport {
            return Ok(());
        }
        let prepared = self.execution.prepare_resize(&self.context, size)?;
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
        // Extents::for_device checks the same device limit that the presenter checks.
        self.execution.install_resize(&self.context, prepared)?;
        self.viewport = extents.map(|extents| extents.surface);
        Ok(())
    }
}
