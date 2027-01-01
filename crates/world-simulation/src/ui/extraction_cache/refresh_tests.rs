use super::*;
use crate::ui::geometry::{UiExtraUv, UiGeometry, UiVertex};
use crate::ui::{Canvas, CanvasMode, CanvasRenderer, RectTransform, UiLimits};
use crate::{ComponentDesc, ObjectDesc, ParentSpace, WorldSettings};
use std::sync::Arc;

struct Fixture {
    world: World,
    fonts: FontBook,
    orders: CanvasOrders,
    root: ObjectHandle,
    leaves: [ObjectHandle; 2],
}

impl Fixture {
    fn new() -> Self {
        let mut world = World::new(WorldSettings::default()).unwrap();
        let root = world.create_object(ObjectDesc::default()).unwrap();
        let rect = || ComponentDesc::RectTransform(RectTransform::default());
        world.add_component(root, rect()).unwrap();
        world
            .add_component(
                root,
                ComponentDesc::Canvas(Canvas {
                    mode: CanvasMode::ScreenSpaceOverlay,
                    ..Default::default()
                }),
            )
            .unwrap();
        let leaves = [(); 2].map(|()| {
            let leaf = world.create_object(ObjectDesc::default()).unwrap();
            world
                .set_parent(leaf, Some(root), ParentSpace::KeepLocal)
                .unwrap();
            world.add_component(leaf, rect()).unwrap();
            world
                .add_component(leaf, ComponentDesc::CanvasRenderer(drawn_renderer()))
                .unwrap();
            leaf
        });
        Self {
            world,
            fonts: FontBook::new(UiLimits::default()).unwrap(),
            orders: CanvasOrders::default(),
            root,
            leaves,
        }
    }

    fn prepare(&mut self, times: Option<&mut PrepareTimes>) {
        self.orders
            .prepare(&self.world, times, &self.fonts, [640, 480], None)
            .unwrap();
    }

    fn counts(&mut self) -> [u64; 3] {
        let mut times = PrepareTimes::default();
        self.prepare(Some(&mut times));
        let c = times.counts;
        [c.leaf_patches, c.whole_refreshes, c.fallbacks]
    }

    fn queue_leaves(&mut self) {
        self.prepare(None);
        for leaf in [self.leaves[0], self.leaves[1], self.leaves[0]] {
            let patch = self.orders.patchable_root(&self.world, leaf, 0);
            assert_eq!(patch, Some(self.root));
            self.orders.mark_render(self.root, ROWS, leaf, patch);
        }
    }

    /// Queues both leaves and an object outside the canvas, so the patch fails after the
    /// leaves' rows have been replaced.
    fn queue_failing_patch(&mut self) {
        let outside = self.world.create_object(ObjectDesc::default()).unwrap();
        self.queue_leaves();
        self.orders
            .mark_render(self.root, ROWS, outside, Some(self.root));
    }
}

fn add_canvas(world: &mut World, draws: usize) -> (ObjectHandle, Vec<ObjectHandle>) {
    let root = world.create_object(ObjectDesc::default()).unwrap();
    world
        .add_component(root, ComponentDesc::RectTransform(RectTransform::default()))
        .unwrap();
    world
        .add_component(
            root,
            ComponentDesc::Canvas(Canvas {
                mode: CanvasMode::ScreenSpaceOverlay,
                ..Default::default()
            }),
        )
        .unwrap();
    let leaves = (0..draws)
        .map(|_| {
            let leaf = world.create_object(ObjectDesc::default()).unwrap();
            world
                .set_parent(leaf, Some(root), ParentSpace::KeepLocal)
                .unwrap();
            world
                .add_component(leaf, ComponentDesc::RectTransform(RectTransform::default()))
                .unwrap();
            world
                .add_component(leaf, ComponentDesc::CanvasRenderer(drawn_renderer()))
                .unwrap();
            leaf
        })
        .collect();
    (root, leaves)
}

fn drawn_renderer() -> CanvasRenderer {
    let vertices = [
        [-1.0, -1.0, 0.0],
        [-1.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, -1.0, 0.0],
    ]
    .map(|position| UiVertex {
        position,
        uv: [0.0; 2],
        color: [1.0; 4],
        normal: [0.0; 3],
        extra_uv: UiExtraUv::default(),
    });
    let geometry = UiGeometry::new(vertices.into(), vec![0, 1, 2, 2, 3, 0]).unwrap();
    CanvasRenderer {
        geometry: Some(Arc::new(geometry)),
        ..Default::default()
    }
}

#[test]
fn cold_refresh_counts_one_partition_and_clean_reuse_counts_nothing() {
    let mut f = Fixture::new();
    assert_eq!(f.counts(), [0, 1, 0]);
    assert_eq!(f.counts(), [0; 3]);
}

#[test]
fn successful_patches_count_distinct_objects() {
    let mut f = Fixture::new();
    f.queue_leaves();
    let mut patch = PrepareTimes::default();
    f.prepare(Some(&mut patch));
    assert_eq!(
        patch.counts,
        UiRefreshCounts {
            leaf_patches: 2,
            ..Default::default()
        }
    );
    assert_eq!(patch.changed.len(), 1);
    let row = patch.changed.first().unwrap();
    assert_eq!(row.root, f.root);
    assert_eq!(row.kind, "patch");
    assert_eq!(row.changed_objects, 2);
    assert_eq!(row.draws, 2);
    assert_eq!(row.nodes, 3);
    f.queue_leaves();
    f.prepare(None);
    assert_eq!(f.counts(), [0; 3]);
}

#[test]
fn whole_refresh_supersedes_queued_objects() {
    let mut f = Fixture::new();
    f.queue_leaves();
    f.orders.mark(f.root, LAYOUT);
    assert_eq!(f.counts(), [0, 1, 0]);
    assert_eq!(f.counts(), [0; 3]);
}

#[test]
fn failed_patch_counts_only_a_whole_refresh_and_its_fallback() {
    let mut f = Fixture::new();
    f.queue_failing_patch();
    assert_eq!(f.counts(), [0, 1, 1]);
    assert_eq!(f.counts(), [0; 3]);
}

#[test]
fn profiled_refresh_rows_report_draws_totals_and_clean_reuse() {
    let mut f = Fixture::new();
    let mut first = PrepareTimes::default();
    f.prepare(Some(&mut first));
    assert_eq!(first.canvas_count, 1);
    assert_eq!(first.draw_count, 2);
    assert_eq!(first.changed.len(), 1);
    let row = first.changed.first().unwrap();
    assert_eq!(row.root, f.root);
    assert_eq!(row.kind, "whole");
    assert_eq!(row.changed_objects, 0);
    assert_eq!(row.draws, 2);
    assert_eq!(row.nodes, 3);

    let mut clean = PrepareTimes::default();
    f.prepare(Some(&mut clean));
    assert_eq!(clean.changed.len(), 0);
    assert_eq!((clean.canvas_count, clean.draw_count), (1, 2));
}

#[test]
fn profiled_refresh_rows_distinguish_patch_whole_and_fallback_flags() {
    let mut f = Fixture::new();
    f.queue_leaves();
    let mut patch = PrepareTimes::default();
    f.prepare(Some(&mut patch));
    let patch_row = patch.changed.first().unwrap();
    assert_eq!((patch_row.kind, patch_row.flags), ("patch", ROWS));

    f.queue_leaves();
    f.orders.mark(f.root, LAYOUT);
    let mut whole = PrepareTimes::default();
    f.prepare(Some(&mut whole));
    let whole_row = whole.changed.first().unwrap();
    assert_eq!((whole_row.kind, whole_row.flags), ("whole", LAYOUT));

    f.queue_failing_patch();
    let mut fallback = PrepareTimes::default();
    f.prepare(Some(&mut fallback));
    let fallback_row = fallback.changed.first().unwrap();
    assert_eq!((fallback_row.kind, fallback_row.flags), ("fallback", ROWS));
}

#[test]
fn canvas_rows_are_scoped_and_totals_include_both_canvases_and_removal() {
    let mut f = Fixture::new();
    let (other, other_leaves) = add_canvas(&mut f.world, 1);
    f.prepare(None);
    f.orders
        .mark_render(other, ROWS, other_leaves[0], Some(other));
    let mut changed = PrepareTimes::default();
    f.prepare(Some(&mut changed));
    assert_eq!((changed.canvas_count, changed.draw_count), (2, 3));
    assert_eq!(changed.changed.len(), 1);
    let row = changed.changed.first().unwrap();
    assert_eq!(row.root, other);
    assert_eq!((row.draws, row.nodes, row.changed_objects), (1, 2, 1));

    f.world.destroy_object(other).unwrap();
    let mut removed = PrepareTimes::default();
    f.prepare(Some(&mut removed));
    assert_eq!((removed.canvas_count, removed.draw_count), (1, 2));
}
