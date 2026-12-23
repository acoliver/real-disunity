use super::TargetDeclaration;
use std::sync::Arc;
use worldrunner_render_post::AttachmentView;

#[derive(Clone)]
pub(crate) struct RouteViews(Arc<dyn RouteViewLookup + Send + Sync>);

trait RouteViewLookup {
    fn lookup(&self, name: &str) -> Option<AttachmentView>;
}

impl<F> RouteViewLookup for F
where
    F: Fn(&str) -> Option<AttachmentView> + Send + Sync,
{
    fn lookup(&self, name: &str) -> Option<AttachmentView> {
        self(name)
    }
}

impl RouteViews {
    pub(crate) fn new(
        lookup: impl Fn(&str) -> Option<AttachmentView> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(lookup))
    }

    pub(crate) fn lookup(&self, name: &str) -> Option<AttachmentView> {
        self.0.lookup(name)
    }
}

#[derive(Clone)]
pub(crate) struct RouteTarget {
    declaration: TargetDeclaration,
    source: RouteViews,
}

impl RouteTarget {
    pub(crate) fn new(declaration: TargetDeclaration, source: RouteViews) -> Self {
        Self {
            declaration,
            source,
        }
    }

    pub(crate) fn current(&self) -> Option<AttachmentView> {
        self.source.lookup(self.declaration.name)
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
