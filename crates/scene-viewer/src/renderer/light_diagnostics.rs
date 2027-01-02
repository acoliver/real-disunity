//! Opens and reads local-light captures around the viewer's own frame encode.
use super::Renderer;
use crate::retained::RenderHost;
use crate::retained::{FrameLightDiagnostics, UnmeasuredFrame};
use worldrunner_render_scene::draw::{
    LocalLightCapture, LocalLightDiagnosticsError, PendingLocalLightDiagnostics,
};

/// Per-renderer capture state. `armed` carries the frame id for one encode; `spent` tells the host
/// the frame used a request, whether it was measured, failed or had nothing to measure.
#[derive(Debug, Default)]
pub(super) struct LightCaptures {
    armed: Option<u64>,
    spent: bool,
    spent_frame: Option<u64>,
    pending: Vec<(u64, PendingLocalLightDiagnostics)>,
    failed: Vec<(u64, LocalLightDiagnosticsError)>,
    skipped: Vec<(u64, UnmeasuredFrame)>,
}

impl LightCaptures {
    /// Arms the next encode for `frame_id`, the id its GPU timing will use, if requested.
    pub(super) fn arm(&mut self, requested: bool, frame_id: u64) {
        self.armed = requested.then_some(frame_id);
        self.spent = false;
        self.spent_frame = None;
    }

    /// Records that a game screen replaced the stock scene this frame.
    pub(super) fn skip_game_screen(&mut self) {
        self.skip(UnmeasuredFrame::GameScreen);
    }

    fn skip(&mut self, reason: UnmeasuredFrame) {
        if let Some(frame_id) = self.armed.take() {
            self.spent = true;
            self.spent_frame = Some(frame_id);
            self.skipped.push((frame_id, reason));
        }
    }

    /// Whether this frame spent one request; disarms for the next frame. An encoded frame still
    /// armed never reached the stock scene passes, which only depth fitting causes. A failed
    /// encode ends the session, so it spends nothing.
    pub(super) fn take_spent(&mut self, encoded: bool) -> bool {
        if encoded {
            self.skip(UnmeasuredFrame::DepthFitted);
        } else if self.spent {
            self.rollback_spent_frame();
        }
        self.armed = None;
        self.spent_frame = None;
        std::mem::take(&mut self.spent)
    }

    fn rollback_spent_frame(&mut self) {
        let Some(frame_id) = self.spent_frame else {
            return;
        };
        self.pending.retain(|(id, _)| *id != frame_id);
        self.failed.retain(|(id, _)| *id != frame_id);
        self.skipped.retain(|(id, _)| *id != frame_id);
        self.spent = false;
    }

    /// Cancels capture state recorded on an encoder that will not be submitted.
    pub(super) fn cancel(
        &mut self,
        resident: &mut super::Resident,
        encoder: &wgpu::CommandEncoder,
        capture: Option<(u64, LocalLightCapture)>,
    ) {
        if let Some((frame_id, mut token)) = capture {
            let _ = resident
                .scene_mut()
                .cancel_local_light_diagnostics(encoder, &mut token);
            self.spent_frame = Some(frame_id);
        }
        self.rollback_spent_frame();
    }

    /// Opens a capture on `encoder` before the scene passes record, if this frame is armed.
    pub(super) fn begin(
        &mut self,
        resident: &mut super::Resident,
        context: &super::GpuContext,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Option<(u64, LocalLightCapture)> {
        let frame_id = self.armed.take()?;
        self.spent = true;
        self.spent_frame = Some(frame_id);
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

    /// Hands the host every failure, unmeasured frame and finished readback. Unfinished readbacks
    /// stay for a later frame.
    fn collect(&mut self, host: &mut RenderHost) {
        for (frame_id, error) in self.failed.drain(..) {
            host.light_diagnostics
                .deliver(FrameLightDiagnostics::Unavailable { frame_id, error });
        }
        for (frame_id, reason) in self.skipped.drain(..) {
            host.light_diagnostics
                .deliver(FrameLightDiagnostics::Unmeasured { frame_id, reason });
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
    pub(super) fn collect_light_diagnostics(&mut self, host: &mut RenderHost) {
        self.light_capture.collect(host);
    }
}
