//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl SurfaceExecution {
    pub(in super::super) fn submit_with_completion(
        &self,
        ready: ReadyFrame,
        commands: wgpu::CommandBuffer,
        context: &GpuContext,
        register: impl FnOnce(Box<dyn FnOnce() + Send>),
    ) -> worldrunner_render_gpu::flight::CompletionTicket {
        let ticket = self.flight.submit_with_completion(
            ready.admission,
            context.submission(),
            [commands],
            register,
        );
        self.window().pre_present_notify();
        context
            .queue()
            .present(ready.frame.surface.expect("surface frame"));
        ticket
    }
}
