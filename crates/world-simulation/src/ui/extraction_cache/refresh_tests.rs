use super::*;
use crate::ui::{Canvas, CanvasMode, CanvasRenderer, RectTransform, UiLimits};
use crate::{ComponentDesc, ObjectDesc, ParentSpace, WorldSettings};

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
                .add_component(
                    leaf,
                    ComponentDesc::CanvasRenderer(CanvasRenderer::default()),
                )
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
    assert_eq!(f.counts(), [2, 0, 0]);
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
    f.queue_leaves();
    // Force a stale second entry after the first object's rows have been patched.
    f.orders
        .partitions
        .get_mut(&f.root)
        .unwrap()
        .preorder
        .remove(&f.leaves[1]);
    assert_eq!(f.counts(), [0, 1, 1]);
    assert_eq!(f.counts(), [0; 3]);
}
