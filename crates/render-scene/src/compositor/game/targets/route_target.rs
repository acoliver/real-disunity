use super::TargetDeclaration;
use std::sync::Arc;
use worldrunner_render_post::AttachmentView;

/// Finds the current view of a route target by name.
trait RouteViews: Send + Sync {
    fn find(&self, name: &str) -> Option<AttachmentView>;
}

impl<F: Fn(&str) -> Option<AttachmentView> + Send + Sync> RouteViews for F {
    fn find(&self, name: &str) -> Option<AttachmentView> {
        self(name)
    }
}

/// A shared lookup of the route's current target views.
#[derive(Clone)]
pub(crate) struct RouteViewFn(Arc<dyn RouteViews>);

impl RouteViewFn {
    pub(crate) fn new(
        view: impl Fn(&str) -> Option<AttachmentView> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(view))
    }

    pub(crate) fn view(&self, name: &str) -> Option<AttachmentView> {
        self.0.find(name)
    }
}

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
        self.source.view(self.declaration.name)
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
