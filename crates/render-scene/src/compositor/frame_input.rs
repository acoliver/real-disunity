//! The per-frame data a caller hands to [`super::FrameRenderer::encode_frame`].

use crate::frame::FrameUniform;

/// The camera-dependent data of one frame.
#[derive(Clone, Copy)]
pub struct FrameInput<'a> {
    /// The frame's uniform block and selection coordinates.
    pub uniform: FrameUniform,
    /// The bind group that supplies shared shadows, or `None` when the frame has none.
    pub shadow: Option<&'a wgpu::BindGroup>,
}

/// Stock authors already know whether their pass list contains stock mesh alpha.
pub(crate) struct ComposedFrameInput<'a> {
    pub frame: FrameInput<'a>,
    pub mesh_alpha: Option<bool>,
}
