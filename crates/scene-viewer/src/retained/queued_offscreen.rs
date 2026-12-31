use std::sync::Arc;
use worldrunner_render_post::ResourceRef;
use worldrunner_render_program::offscreen::{AdmittedOffscreen, PendingOffscreen};

/// Offscreen work waiting for a frame.
pub(crate) enum QueuedOffscreen {
    /// No frame has admitted it.
    Pending(Box<PendingOffscreen>),
    /// A frame admitted it and was then refused for memory.
    Admitted(Arc<AdmittedOffscreen>),
}

impl QueuedOffscreen {
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn pending(&self) -> Option<&PendingOffscreen> {
        match self {
            Self::Pending(packet) => Some(packet),
            Self::Admitted(_) => None,
        }
    }

    pub(crate) fn exports_texture(&self, resource: ResourceRef, texture: &wgpu::Texture) -> bool {
        match self {
            Self::Pending(packet) => packet.exports_texture(resource, texture),
            Self::Admitted(packet) => packet.exports_texture(resource, texture),
        }
    }
}
