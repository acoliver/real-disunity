use std::sync::Arc;
use worldrunner_render_post::ResourceRef;
use worldrunner_render_program::offscreen::{AdmittedOffscreen, PendingOffscreen};

pub(crate) enum QueuedOffscreen {
    Pending(PendingOffscreen),
    Admitted(Arc<AdmittedOffscreen>),
}

impl QueuedOffscreen {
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
