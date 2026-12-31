use crate::retained::offscreen_slot::Settlement;
use crate::retained::queued_offscreen::QueuedOffscreen;
use worldrunner_render_gpu::flight::CompletionTicket;

use super::{Renderer, capture};
use crate::{RenderHost, ViewerError};

impl Renderer {
    pub(super) fn prepare_scene_for_admission(
        &mut self,
        view: &worldrunner_render_scene::SceneView,
        slot: usize,
        host: Option<&RenderHost>,
    ) -> Result<bool, ViewerError> {
        match self.prepare_admitted_scene(view, slot, host) {
            Ok(()) => Ok(true),
            Err(error) if host.is_some() && self.record_capacity_refusal(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(super) fn arm_light_capture_for_frame(&mut self, host: Option<&RenderHost>) {
        self.light_capture.arm(
            host.is_some_and(|host| host.light_diagnostics.has_request()),
            self.streaming.captures.next_frame(),
        );
    }

    pub(super) fn prepare_admitted_capture(
        &mut self,
        host: Option<&mut RenderHost>,
        view: &worldrunner_render_scene::SceneView,
        shape: super::execution::OutputShape,
    ) -> Result<Option<capture::HostCapture>, ViewerError> {
        let Some(host) = host else {
            return Ok(Some(self.prepare_host_capture(None, view, shape)?));
        };
        if let Err(error) = self.offer_host_screens(Some(&*host)) {
            return self.capacity_or_error(error);
        }
        match self.prepare_host_capture(Some(host), view, shape) {
            Ok(capture) => Ok(Some(capture)),
            Err(error) => self.capacity_or_error(error),
        }
    }

    fn capacity_or_error<T>(&mut self, error: ViewerError) -> Result<Option<T>, ViewerError> {
        if self.record_capacity_refusal(&error) {
            Ok(None)
        } else {
            Err(error)
        }
    }

    /// Records a capacity refusal that leaves the current frame unsubmitted and retryable.
    pub(super) fn record_capacity_refusal(&mut self, error: &ViewerError) -> bool {
        let Some(refusal) = error.capacity_refusal() else {
            return false;
        };
        self.frame_refusal = Some(refusal);
        true
    }

    pub(super) fn record_capacity_refusal_and_restore(
        &mut self,
        error: &ViewerError,
        returned: (
            Option<&mut RenderHost>,
            &mut Option<QueuedOffscreen>,
            &mut Option<Settlement<CompletionTicket>>,
        ),
    ) -> bool {
        let (Some(host), packet, settlement) = returned else {
            return false;
        };
        if !self.record_capacity_refusal(error) {
            return false;
        }
        self.first_drawable_capture = None;
        self.light_capture.take_spent(false);
        self.put_back_capacity_refused(host, packet.take(), settlement.take());
        true
    }

    pub(super) fn put_back_capacity_refused(
        &mut self,
        host: &mut RenderHost,
        packet: Option<QueuedOffscreen>,
        settlement: Option<Settlement<CompletionTicket>>,
    ) {
        self.resident.scene_mut().clear_offscreen_operations();
        if let (Some(packet), Some(settlement)) = (packet, settlement) {
            host.offscreen.put_back(packet, settlement);
        }
    }
}
