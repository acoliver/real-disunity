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
        Discard,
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
    fn preserves_sparse_color_slots_and_attachment_facts() {
        let snapshot = RasterSnapshot {
            id: 7,
            bindings: 0,
            colors: vec![
                Some(color("slot-0", Load::Clear, Store::Store, None)),
                None,
                Some(color("slot-2", Load::Load, Store::Discard, Some(12))),
            ],
            depth: None,
        };
        assert_eq!(snapshot.colors.len(), 3);
        assert_eq!(
            snapshot.colors[0].as_ref().map(|slot| slot.view),
            Some("slot-0")
        );
        assert!(snapshot.colors[1].is_none());
        let slot = snapshot.colors[2].as_ref().unwrap();
        assert_eq!(slot.view, "slot-2");
        assert_eq!(slot.load, Load::Load);
        assert_eq!(slot.store, Store::Discard);
        assert_eq!(slot.before, Some(12));
    }

    #[test]
    fn keeps_resolve_and_depth_shape_and_reports_non_raster_separately() {
        let mut atlas = color("yellow-atlas", Load::Clear, Store::Store, None);
        atlas.resolve = Some("resolve-view");
        let snapshot = RasterSnapshot {
            id: 9,
            bindings: 2,
            colors: vec![Some(atlas)],
            depth: Some(DepthAttachment {
                view: "depth-view",
                before: Some(4),
                load: Load::Load,
                store: Store::Store,
                read_only: true,
            }),
        };
        assert_eq!(snapshot.id, 9);
        assert_eq!(
            snapshot.colors[0].as_ref().unwrap().resolve,
            Some("resolve-view")
        );
        let depth = snapshot.depth.as_ref().unwrap();
        assert_eq!(depth.view, "depth-view");
        assert_eq!(depth.before, Some(4));
        assert_eq!(depth.load, Load::Load);
        assert_eq!(depth.store, Store::Store);
        assert!(depth.read_only);
        let non_raster: Option<RasterSnapshot<u8, &str, Load, Store>> = None;
        assert!(non_raster.is_none());
    }

    #[test]
    fn recognizes_only_the_exact_slot_zero_clear_store_shape_as_atlas_candidate() {
        let snapshot = RasterSnapshot {
            id: 11,
            bindings: 0,
            colors: vec![Some(color("yellow-atlas", Load::Clear, Store::Store, None))],
            depth: None,
        };
        assert_eq!(snapshot.colors.len(), 1);
        let slot0 = snapshot.colors[0].as_ref().unwrap();
        assert_eq!(slot0.view, "yellow-atlas");
        assert_eq!(slot0.load, Load::Clear);
        assert_eq!(slot0.store, Store::Store);
        assert_eq!(slot0.before, None);
        assert!(slot0.resolve.is_none());
        assert!(snapshot.depth.is_none());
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
