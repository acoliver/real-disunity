//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl SceneGpu {
    pub(crate) fn current_frame(&self) -> Option<crate::frame::FrameUniform> {
        self.frame.load()
    }

    pub(crate) fn frame_buffer(&self) -> &wgpu::Buffer {
        &self.frame_buffer
    }
}
