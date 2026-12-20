//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl SurfaceExecution {
    /// Whether the surface keeps a native window. The render thread must never hold one.
    pub fn holds_window(&self) -> bool {
        self.window.is_some()
    }

    pub(in super::super) fn submit_with_completion(
        &mut self,
        ready: ReadyFrame,
        commands: wgpu::CommandBuffer,
        context: &GpuContext,
        acknowledge: impl FnOnce(worldrunner_render_gpu::submission::Completion) + Send + 'static,
    ) -> worldrunner_render_gpu::flight::CompletionTicket {
        assert!(ready.frame.presents, "a presenting frame");
        let mut surface = NativeSurface {
            execution: self,
            context,
            output: SurfaceOutput::Drawable,
        };
        let AcquiredFrame::Frame(drawable) = surface.acquire_drawable().unwrap() else {
            panic!("native surface must supply a drawable");
        };
        self.window().pre_present_notify();
        let ticket = self.flight.submit_with_completion(
            ready.admission,
            context.submission(),
            [commands],
            Some(drawable),
            acknowledge,
        );
        self.presenting = Some(ticket.submitted().clone());
        ticket
    }
}
