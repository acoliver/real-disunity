use super::*;
use crate::ui::geometry::{UiExtraUv, UiGeometry, UiVertex};
use crate::ui::{Canvas, CanvasGroup, CanvasMode, CanvasRenderer, RectTransform, UiLimits};
use crate::{ComponentDesc, LocalTransform, ObjectDesc, ParentSpace, WorldSettings};
use glam::Vec2;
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

    /// Queues both leaves and an object outside the canvas, so the patch fails after the
    /// leaves' rows have been replaced.
    fn queue_failing_patch(&mut self) {
        let outside = self.world.create_object(ObjectDesc::default()).unwrap();
        self.queue_leaves();
        self.orders
            .mark_render(self.root, ROWS, outside, Some(self.root), Cause::Render);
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

    f.queue_failing_patch();
    let mut times = PrepareTimes::default();
    f.prepare(Some(&mut times));
    assert_eq!(times.counts.nodes, 3);
    assert_eq!(times.counts.rectangles, 3);
    assert_eq!(times.counts.hidden_rectangles, 0);
    assert_eq!(times.counts.changed_rectangles, 0);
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
        .mark_render(other, ROWS, other_leaves[0], Some(other), Cause::Render);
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

#[test]
fn profiled_refresh_counts_added_and_removed_rectangles_exactly() {
    let mut f = Fixture::new();
    f.prepare(None);
    let rect = f
        .world
        .owned_components(&[f.leaves[0]])
        .into_iter()
        .find(|handle| {
            f.world
                .component(*handle)
                .is_ok_and(|component| matches!(component.desc, ComponentDesc::RectTransform(_)))
        })
        .unwrap();
    f.world.remove_component(rect).unwrap();
    let mut removed = PrepareTimes::default();
    f.prepare(Some(&mut removed));
    assert_eq!(removed.counts.nodes, 3);
    assert_eq!(removed.counts.rectangles, 2);
    assert_eq!(removed.counts.hidden_rectangles, 0);
    assert_eq!(removed.counts.changed_rectangles, 2);

    f.world
        .add_component(
            f.leaves[0],
            ComponentDesc::RectTransform(RectTransform::default()),
        )
        .unwrap();
    let mut added = PrepareTimes::default();
    f.prepare(Some(&mut added));
    assert_eq!(added.counts.nodes, 3);
    assert_eq!(added.counts.rectangles, 3);
    assert_eq!(added.counts.hidden_rectangles, 0);
    assert_eq!(added.counts.changed_rectangles, 2);
}

#[test]
fn profiled_parent_movement_counts_nested_descendants() {
    let mut world = World::new(WorldSettings::default()).unwrap();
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
    let parent = world.create_object(ObjectDesc::default()).unwrap();
    world
        .set_parent(parent, Some(root), ParentSpace::KeepLocal)
        .unwrap();
    world
        .add_component(
            parent,
            ComponentDesc::RectTransform(RectTransform::default()),
        )
        .unwrap();
    for _ in 0..2 {
        let child = world.create_object(ObjectDesc::default()).unwrap();
        world
            .set_parent(child, Some(parent), ParentSpace::KeepLocal)
            .unwrap();
        world
            .add_component(
                child,
                ComponentDesc::RectTransform(RectTransform::default()),
            )
            .unwrap();
    }
    let fonts = FontBook::new(UiLimits::default()).unwrap();
    let mut orders = CanvasOrders::default();
    orders
        .prepare(&world, None, &fonts, [640, 480], None)
        .unwrap();
    let rect = world
        .owned_components(&[parent])
        .into_iter()
        .find(|handle| {
            world
                .component(*handle)
                .is_ok_and(|component| matches!(component.desc, ComponentDesc::RectTransform(_)))
        })
        .unwrap();
    let mut changed = RectTransform::default();
    changed.anchored_position.x = 2.0;
    world
        .set_component(rect, ComponentDesc::RectTransform(changed))
        .unwrap();
    let mut times = PrepareTimes::default();
    orders
        .prepare(&world, Some(&mut times), &fonts, [640, 480], None)
        .unwrap();
    assert_eq!(times.counts.nodes, 4);
    assert_eq!(times.counts.rectangles, 4);
    assert_eq!(times.counts.hidden_rectangles, 0);
    assert_eq!(times.counts.changed_rectangles, 3);
}

#[test]
fn profiled_refresh_counts_nodes_hidden_rectangles_and_changes_exactly() {
    let mut f = Fixture::new();
    f.prepare(None);

    let mut moved = RectTransform::default();
    moved.anchored_position.x = 3.0;
    let component = f
        .world
        .owned_components(&[f.leaves[0]])
        .into_iter()
        .find(|handle| {
            f.world
                .component(*handle)
                .is_ok_and(|component| matches!(component.desc, ComponentDesc::RectTransform(_)))
        })
        .unwrap();
    f.world
        .set_component(component, ComponentDesc::RectTransform(moved))
        .unwrap();
    let mut moved_times = PrepareTimes::default();
    f.prepare(Some(&mut moved_times));
    assert_eq!(moved_times.counts.nodes, 3);
    assert_eq!(moved_times.counts.rectangles, 3);
    assert_eq!(moved_times.counts.hidden_rectangles, 0);
    assert_eq!(moved_times.counts.changed_rectangles, 1);

    f.world.set_active(f.leaves[1], false).unwrap();
    let mut hidden_times = PrepareTimes::default();
    f.prepare(Some(&mut hidden_times));
    assert_eq!(hidden_times.counts.nodes, 3);
    assert_eq!(hidden_times.counts.rectangles, 2);
    assert_eq!(hidden_times.counts.hidden_rectangles, 1);
    assert_eq!(hidden_times.counts.changed_rectangles, 1);
}

fn duration_samples(samples: &[Duration]) -> (Duration, Duration) {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
    (median, p95)
}

fn refresh_part_sum(parts: RefreshTimes) -> Duration {
    parts.remove_dependencies
        + parts.add_dependencies
        + parts.owned_components
        + parts.ancestry
        + parts.refresh_clips
        + parts.uses_mask
        + parts.drop_previous_layout
        + parts.layout_dependencies
        + parts.layout
        + parts.counting
        + parts.rows
}

#[test]
#[ignore = "release-mode synthetic refresh timing"]
fn refresh_phase_timing() {
    use crate::ui::contribution::extract_ui;

    const WARMUP: usize = 20;
    const SAMPLES: usize = 240;
    for node_count in [1_000, 4_000, 16_000] {
        for shape in ["flat", "mostly_hidden", "nested_leaf", "nested_parent"] {
            let mut world = World::new(WorldSettings::default()).unwrap();
            let (root, leaves, movers) = if shape == "flat" || shape == "mostly_hidden" {
                let (root, leaves) = add_canvas(&mut world, node_count - 1);
                if shape == "mostly_hidden" {
                    for &leaf in leaves.iter().skip(1) {
                        world.set_active(leaf, false).unwrap();
                    }
                }
                let rect = world
                    .owned_components(&[leaves[0]])
                    .into_iter()
                    .find(|handle| {
                        world.component(*handle).is_ok_and(|component| {
                            matches!(component.desc, ComponentDesc::RectTransform(_))
                        })
                    })
                    .unwrap();
                (root, leaves, vec![rect])
            } else {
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
                // Centred rectangles ignore a parent's resize, so the moving parent needs stretched ones below it.
                let below = if shape == "nested_parent" {
                    RectTransform {
                        anchor_min: Vec2::ZERO,
                        anchor_max: Vec2::ONE,
                        size_delta: Vec2::ZERO,
                        ..Default::default()
                    }
                } else {
                    RectTransform::default()
                };
                let mut parent = root;
                let mut chain = vec![root];
                for _ in 0..9 {
                    let node = world.create_object(ObjectDesc::default()).unwrap();
                    world
                        .set_parent(node, Some(parent), ParentSpace::KeepLocal)
                        .unwrap();
                    world
                        .add_component(node, ComponentDesc::RectTransform(below))
                        .unwrap();
                    parent = node;
                    chain.push(node);
                }
                let leaves = (0..node_count - chain.len())
                    .map(|_| {
                        let leaf = world.create_object(ObjectDesc::default()).unwrap();
                        world
                            .set_parent(leaf, Some(parent), ParentSpace::KeepLocal)
                            .unwrap();
                        world
                            .add_component(leaf, ComponentDesc::RectTransform(below))
                            .unwrap();
                        world
                            .add_component(leaf, ComponentDesc::CanvasRenderer(drawn_renderer()))
                            .unwrap();
                        leaf
                    })
                    .collect::<Vec<_>>();
                let moving = if shape == "nested_parent" {
                    chain[2]
                } else {
                    leaves[0]
                };
                let rect = world
                    .owned_components(&[moving])
                    .into_iter()
                    .find(|handle| {
                        world.component(*handle).is_ok_and(|component| {
                            matches!(component.desc, ComponentDesc::RectTransform(_))
                        })
                    })
                    .unwrap();
                (root, leaves, vec![rect])
            };
            assert_eq!(world.subtree(root).unwrap().len(), node_count);
            let rect = movers[0];
            let fonts = FontBook::new(UiLimits::default()).unwrap();
            let mut orders = CanvasOrders::default();
            orders
                .prepare(&world, None, &fonts, [640, 480], None)
                .unwrap();
            let mut totals = Vec::with_capacity(SAMPLES);
            let mut parts = Vec::with_capacity(SAMPLES);
            let mut measured_counts = UiRefreshCounts::default();
            for iteration in 0..(WARMUP + SAMPLES) {
                let ComponentDesc::RectTransform(mut value) =
                    world.component(rect).unwrap().desc.clone()
                else {
                    unreachable!()
                };
                value.size_delta.x = if iteration % 2 == 0 { 1.0 } else { 2.0 };
                world
                    .set_component(rect, ComponentDesc::RectTransform(value))
                    .unwrap();
                let mut times = PrepareTimes::default();
                let prepared = orders
                    .prepare(&world, Some(&mut times), &fonts, [640, 480], None)
                    .unwrap();
                assert!(refresh_part_sum(times.parts) <= times.refresh + times.parts.counting);
                measured_counts = times.counts.clone();
                if iteration + 1 == WARMUP + SAMPLES {
                    let fresh = extract_ui(&world, &fonts, [640, 480]).unwrap();
                    assert_eq!(prepared.plan, fresh);
                }
                if iteration >= WARMUP {
                    totals.push(times.refresh);
                    parts.push(times.parts);
                }
                std::hint::black_box(prepared);
            }
            let (median, p95) = duration_samples(&totals);
            assert_eq!(measured_counts.nodes, node_count as u64, "{shape}");
            if shape == "mostly_hidden" {
                assert!(measured_counts.hidden_rectangles > 0, "{measured_counts:?}");
            }
            if shape == "nested_parent" {
                assert!(
                    measured_counts.changed_rectangles > 1,
                    "{measured_counts:?}"
                );
            }
            println!(
                "refresh shape={shape} requested_nodes={node_count} nodes={} rectangles={} hidden_rectangles={} changed_rectangles={} samples={SAMPLES} total median={median:?} p95={p95:?}",
                measured_counts.nodes,
                measured_counts.rectangles,
                measured_counts.hidden_rectangles,
                measured_counts.changed_rectangles,
            );
            let field_samples = |get: fn(RefreshTimes) -> Duration| {
                parts.iter().copied().map(get).collect::<Vec<_>>()
            };
            let fields: [(&str, fn(RefreshTimes) -> Duration); 15] = [
                ("remove_dependencies", |p| p.remove_dependencies),
                ("add_dependencies", |p| p.add_dependencies),
                ("layout_dependencies", |p| p.layout_dependencies),
                ("owned_components", |p| p.owned_components),
                ("ancestry", |p| p.ancestry),
                ("refresh_clips", |p| p.refresh_clips),
                ("uses_mask", |p| p.uses_mask),
                ("drop_previous_layout", |p| p.drop_previous_layout),
                ("layout_inputs", |p| p.layout_inputs),
                ("layout_resolve", |p| p.layout_resolve),
                ("layout_rectangles", |p| p.layout_rectangles),
                ("layout_sort", |p| p.layout_sort),
                ("layout", |p| p.layout),
                ("counting", |p| p.counting),
                ("rows", |p| p.rows),
            ];
            for (name, get) in fields {
                let (median, p95) = duration_samples(&field_samples(get));
                println!(
                    "refresh shape={shape} nodes={node_count} {name} median={median:?} p95={p95:?}"
                );
            }
            let unaccounted: Vec<_> = totals
                .iter()
                .zip(&parts)
                .map(|(total, part)| *total + part.counting - refresh_part_sum(*part))
                .collect();
            let (median, p95) = duration_samples(&unaccounted);
            println!(
                "refresh shape={shape} nodes={node_count} unaccounted median={median:?} p95={p95:?}"
            );
            assert!(!leaves.is_empty());
        }
    }
}
