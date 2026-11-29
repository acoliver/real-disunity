//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl ReadbackLayout {
    pub(super) fn unpad(&self, bytes: &[u8]) -> Result<Vec<u8>, OffscreenError> {
        worldrunner_render_post::unpad_rows(
            self.bytes_per_row,
            self.width_bytes,
            self.viewport.height,
            bytes,
        )
        .map_err(output_error)
    }
}

pub(crate) fn wait_for_map(
    deadline: Instant,
    poll: impl FnOnce(Duration) -> Result<wgpu::PollStatus, wgpu::PollError>,
    receive: impl FnOnce(Duration) -> Result<Result<(), wgpu::BufferAsyncError>, mpsc::RecvTimeoutError>,
) -> Result<(), OffscreenError> {
    worldrunner_render_post::wait_for_map(deadline, poll, receive).map_err(output_error)
}
