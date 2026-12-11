//! Opens and reads local-light captures around the viewer's own frame encode.
use super::Renderer;
use crate::RetainedHost;
use crate::retained::FrameLightDiagnostics;
use worldrunner_render_scene::draw::{
    LocalLightCapture, LocalLightDiagnosticsError, PendingLocalLightDiagnostics,
};

/// Per-renderer capture state. `armed` lasts for one frame encode; `opened` reports to the host
/// that a requested frame was spent, whether it measured or failed.
#[derive(Debug, Default)]
pub(super) struct Captures {
    armed: Option<u64>,
    opened: bool,
    pending: Vec<(u64, PendingLocalLightDiagnostics)>,
    failed: Vec<(u64, LocalLightDiagnosticsError)>,
}

impl Captures {
    /// Arms the next encode for `frame_id`, the id its GPU timing will use, if requested.
    pub(super) fn arm(&mut self, requested: bool, frame_id: u64) {
        self.armed = requested.then_some(frame_id);
        self.opened = false;
    }

    /// Whether this frame spent one request; disarms for the next frame.
    pub(super) fn take_opened(&mut self) -> bool {
        self.armed = None;
        std::mem::take(&mut self.opened)
    }

    /// Opens a capture on `encoder` before the scene passes record, if this frame is armed.
    pub(super) fn begin(
        &mut self,
        resident: &mut super::Resident,
        context: &super::GpuContext,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Option<(u64, LocalLightCapture)> {
        let frame_id = self.armed.take()?;
        self.opened = true;
        match resident.scene_mut().begin_local_light_diagnostics(
            context.device(),
            context.adapter(),
            encoder,
            frame_id,
        ) {
            Ok(token) => Some((frame_id, token)),
            Err(error) => {
                self.failed.push((frame_id, error));
                None
            }
        }
    }

    /// Enqueues the histogram readback on the same encoder after the scene passes.
    pub(super) fn finish(
        &mut self,
        resident: &mut super::Resident,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        capture: Option<(u64, LocalLightCapture)>,
    ) {
        let Some((frame_id, mut token)) = capture else {
            return;
        };
        match resident
            .scene_mut()
            .finish_local_light_diagnostics(device, encoder, &mut token)
        {
            Ok(pending) => self.pending.push((frame_id, pending)),
            Err(error) => self.failed.push((frame_id, error)),
        }
    }

    /// Hands the host every failure and every finished readback, in that order. Unfinished
    /// readbacks stay for a later frame.
    fn collect(&mut self, host: &mut RetainedHost) {
        for (frame_id, error) in self.failed.drain(..) {
            host.light_diagnostics
                .deliver(FrameLightDiagnostics::Unavailable { frame_id, error });
        }
        let mut waiting = Vec::with_capacity(self.pending.len());
        for (frame_id, mut pending) in self.pending.drain(..) {
            match pending.try_read(None) {
                Ok(Some(report)) => host
                    .light_diagnostics
                    .deliver(FrameLightDiagnostics::Complete(Box::new(report))),
                Ok(None) => waiting.push((frame_id, pending)),
                Err(error) => host
                    .light_diagnostics
                    .deliver(FrameLightDiagnostics::Unavailable { frame_id, error }),
            }
        }
        self.pending = waiting;
    }
}

impl Renderer {
    /// Delivers finished local-light reports. Call after polling the device.
    pub(super) fn collect_light_diagnostics(&mut self, host: &mut RetainedHost) {
        self.light_capture.collect(host);
    }
}
