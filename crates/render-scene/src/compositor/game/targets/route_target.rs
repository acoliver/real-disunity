use super::TargetDeclaration;
use std::sync::Arc;
use worldrunner_render_post::AttachmentView;

pub(crate) type RouteViewFn = Arc<dyn Fn(&str) -> Option<AttachmentView> + Send + Sync>;

#[derive(Clone)]
pub(crate) struct RouteTarget {
    declaration: TargetDeclaration,
    source: RouteViewFn,
}

impl RouteTarget {
    pub(crate) fn new(declaration: TargetDeclaration, source: RouteViewFn) -> Self {
        Self {
            declaration,
            source,
        }
    }

    pub(crate) fn current(&self) -> Option<AttachmentView> {
        (self.source)(self.declaration.name)
    }

    pub(crate) fn name(&self) -> &'static str {
        self.declaration.name
    }

    pub(crate) fn format(&self) -> wgpu::TextureFormat {
        self.declaration.format
    }

    pub(crate) fn mips(&self) -> u32 {
        self.declaration.mips
    }

    pub(crate) fn extent(&self) -> [u32; 2] {
        self.current().map_or([0, 0], |view| view.size())
    }

    pub(crate) fn texture(&self) -> Option<wgpu::Texture> {
        self.current().map(|view| view.texture().clone())
    }
}
