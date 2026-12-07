//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl SurfaceExecution {
    pub(in super::super) fn submit_with_completion(
        &mut self,
        ready: ReadyFrame,
        commands: wgpu::CommandBuffer,
        context: &GpuContext,
        acknowledge: impl FnOnce(worldrunner_render_gpu::submission::Completion) + Send + 'static,
    ) -> worldrunner_render_gpu::flight::CompletionTicket {
        self.window().pre_present_notify();
        let ticket = self.flight.submit_with_completion(
            ready.admission,
            context.submission(),
            [commands],
            Some(ready.frame.surface.expect("surface frame")),
            acknowledge,
        );
        self.presenting = Some(ticket.submitted().clone());
        ticket
    }
}
