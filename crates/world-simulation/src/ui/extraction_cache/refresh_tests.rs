use super::*;
use crate::ui::{Canvas, CanvasGroup, CanvasMode, CanvasRenderer, RectTransform, UiLimits};
use crate::{ComponentDesc, LocalTransform, ObjectDesc, ParentSpace, WorldSettings};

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

    fn causes(&mut self) -> UiRefreshCauses {
        let mut times = PrepareTimes::default();
        self.prepare(Some(&mut times));
        times.counts.causes
    }

    fn prepare_initially(&mut self) {
        self.prepare(None);
    }

    fn queue_leaves(&mut self) {
        self.prepare(None);
        for leaf in [self.leaves[0], self.leaves[1], self.leaves[0]] {
            let patch = self.orders.patchable_root(&self.world, leaf, 0);
            assert_eq!(patch, Some(self.root));
            self.orders
                .mark_render(self.root, ROWS, leaf, patch, Cause::Render);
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
fn full_resync_is_counted_as_discovery() {
    let mut f = Fixture::new();
    f.prepare_initially();
    f.orders.cursor = PresentationCursor(u64::MAX);
    assert_eq!(
        f.causes(),
        UiRefreshCauses {
            discovery: 1,
            ..Default::default()
        }
    );
}

#[test]
fn hierarchy_change_counts_hierarchy() {
    let mut f = Fixture::new();
    f.prepare_initially();
    let branch = f.world.create_object(ObjectDesc::default()).unwrap();
    f.world
        .set_parent(branch, Some(f.root), ParentSpace::KeepLocal)
        .unwrap();
    f.prepare_initially();
    f.world
        .set_parent(f.leaves[0], Some(branch), ParentSpace::KeepLocal)
        .unwrap();
    assert_eq!(
        f.causes(),
        UiRefreshCauses {
            hierarchy: 1,
            ..Default::default()
        }
    );
}

#[test]
fn activity_change_counts_activity() {
    let mut f = Fixture::new();
    f.prepare_initially();
    f.world.set_active(f.leaves[0], false).unwrap();
    assert_eq!(
        f.causes(),
        UiRefreshCauses {
            activity: 1,
            ..Default::default()
        }
    );
}

#[test]
fn enabled_change_counts_enabled_and_render() {
    let mut f = Fixture::new();
    let group = f
        .world
        .add_component(
            f.leaves[0],
            ComponentDesc::CanvasGroup(CanvasGroup::default()),
        )
        .unwrap();
    f.prepare_initially();
    let ComponentDesc::CanvasGroup(mut value) = f.world.component(group).unwrap().desc.clone()
    else {
        unreachable!()
    };
    value.enabled = false;
    f.world
        .set_component(group, ComponentDesc::CanvasGroup(value))
        .unwrap();
    assert_eq!(
        f.causes(),
        UiRefreshCauses {
            enabled: 1,
            render: 1,
            ..Default::default()
        }
    );
}

#[test]
fn rect_change_counts_rect() {
    let mut f = Fixture::new();
    f.prepare_initially();
    let handle = f
        .world
        .owned_components(&[f.leaves[0]])
        .into_iter()
        .find(|handle| {
            f.world
                .component(*handle)
                .is_ok_and(|component| matches!(component.desc, ComponentDesc::RectTransform(_)))
        })
        .unwrap();
    let ComponentDesc::RectTransform(mut value) = f.world.component(handle).unwrap().desc.clone()
    else {
        unreachable!()
    };
    value.size_delta.x += 1.0;
    f.world
        .set_component(handle, ComponentDesc::RectTransform(value))
        .unwrap();
    assert_eq!(
        f.causes(),
        UiRefreshCauses {
            rect: 1,
            ..Default::default()
        }
    );
}

#[test]
fn local_transform_change_counts_transform() {
    let mut f = Fixture::new();
    f.prepare_initially();
    f.world
        .set_local_transform(
            f.leaves[0],
            LocalTransform {
                translation: glam::Vec3::X,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        f.causes(),
        UiRefreshCauses {
            transform: 1,
            ..Default::default()
        }
    );
}

#[test]
fn unpatchable_render_change_counts_render() {
    let mut f = Fixture::new();
    let group = f
        .world
        .add_component(
            f.leaves[0],
            ComponentDesc::CanvasGroup(CanvasGroup::default()),
        )
        .unwrap();
    f.prepare_initially();
    let ComponentDesc::CanvasGroup(mut value) = f.world.component(group).unwrap().desc.clone()
    else {
        unreachable!()
    };
    value.alpha = 0.5;
    f.world
        .set_component(group, ComponentDesc::CanvasGroup(value))
        .unwrap();
    assert_eq!(
        f.causes(),
        UiRefreshCauses {
            render: 1,
            ..Default::default()
        }
    );
}

#[test]
fn viewport_change_counts_frame_inputs() {
    let mut f = Fixture::new();
    f.prepare_initially();
    let mut times = PrepareTimes::default();
    f.orders
        .prepare(&f.world, Some(&mut times), &f.fonts, [800, 480], None)
        .unwrap();
    assert_eq!(
        times.counts.causes,
        UiRefreshCauses {
            frame_inputs: 1,
            ..Default::default()
        }
    );
}

#[test]
fn two_changes_count_each_cause_once_for_one_partition() {
    let mut f = Fixture::new();
    f.prepare_initially();
    f.world.set_active(f.leaves[0], false).unwrap();
    f.world
        .set_local_transform(
            f.leaves[1],
            LocalTransform {
                translation: glam::Vec3::X,
                ..Default::default()
            },
        )
        .unwrap();
    let mut times = PrepareTimes::default();
    f.prepare(Some(&mut times));
    assert_eq!(times.counts.whole_refreshes, 1);
    assert_eq!(times.counts.causes.activity, 1);
    assert_eq!(times.counts.causes.transform, 1);
}

#[test]
fn patched_leaf_and_clean_prepare_have_no_causes() {
    let mut f = Fixture::new();
    f.prepare_initially();
    f.queue_leaves();
    assert_eq!(f.causes(), UiRefreshCauses::default());
    assert_eq!(f.causes(), UiRefreshCauses::default());
}

#[test]
fn unprofiled_refresh_clears_causes_before_profiled_clean_prepare() {
    let mut f = Fixture::new();
    f.prepare_initially();
    f.world.set_active(f.leaves[0], false).unwrap();
    f.prepare(None);
    assert_eq!(f.causes(), UiRefreshCauses::default());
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
