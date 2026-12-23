use std::iter;

#[derive(Clone)]
pub(super) struct RasterSnapshot<I, V, L, S> {
    pub id: I,
    pub bindings: usize,
    pub colors: Vec<Option<ColorAttachment<V, L, S>>>,
    pub depth: Option<DepthAttachment<V, L, S>>,
}

#[derive(Clone)]
pub(super) struct ColorAttachment<V, L, S> {
    pub view: V,
    pub before: Option<u32>,
    pub load: L,
    pub store: S,
    pub resolve: Option<V>,
}

#[derive(Clone)]
pub(super) struct DepthAttachment<V, L, S> {
    pub view: V,
    pub before: Option<u32>,
    pub load: L,
    pub store: S,
    pub read_only: bool,
}

impl<I, V, L, S> RasterSnapshot<I, V, L, S> {
    pub fn writers(&self) -> impl Iterator<Item = (&V, &'static str)> {
        self.colors
            .iter()
            .flatten()
            .flat_map(|color| {
                iter::once((&color.view, "color"))
                    .chain(color.resolve.as_ref().map(|view| (view, "resolve")))
            })
            .chain(
                self.depth
                    .as_ref()
                    .filter(|depth| !depth.read_only)
                    .map(|depth| (&depth.view, "depth")),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{ColorAttachment, DepthAttachment, RasterSnapshot};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Load {
        Load,
        Clear,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Store {
        Store,
    }

    fn color(
        view: &'static str,
        load: Load,
        store: Store,
        before: Option<u32>,
    ) -> ColorAttachment<&'static str, Load, Store> {
        ColorAttachment {
            view,
            before,
            load,
            store,
            resolve: None,
        }
    }

    #[test]
    fn writer_view_roles_include_resolve_but_exclude_read_only_depth() {
        let mut atlas = color("atlas", Load::Clear, Store::Store, None);
        atlas.resolve = Some("resolved");
        let snapshot = RasterSnapshot {
            id: 1,
            bindings: 0,
            colors: vec![Some(atlas)],
            depth: Some(DepthAttachment {
                view: "depth",
                before: Some(2),
                load: Load::Load,
                store: Store::Store,
                read_only: true,
            }),
        };
        let writers: Vec<_> = snapshot
            .writers()
            .map(|(view, role)| (*view, role))
            .collect();
        assert_eq!(writers, [("atlas", "color"), ("resolved", "resolve")]);
    }
}
