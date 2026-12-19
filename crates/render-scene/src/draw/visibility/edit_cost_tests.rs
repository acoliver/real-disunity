//! How much work a frame does when the camera moves while a placement is edited: which batches
//! and slots the bounds refresh and the batch rows walk, whether a tree is built afresh, and
//! which threads select the views.
use super::large_scene::{walk, world};
use super::select::ROW_WORK;
use super::*;
use crate::instances::slot_bounds::WALKED;
use worldrunner_render_plan::SceneTransform;

fn meshes_of(source: &worldrunner_render_plan::RenderScene) -> Vec<MeshSelection> {
    source
        .geometry()
        .meshes()
        .iter()
        .map(MeshSelection::new)
        .collect()
}

fn ranges(selection: &Selection) -> Vec<(BatchKey, usize, std::ops::Range<u32>)> {
    selection
        .ranges
        .iter()
        .map(|range| (range.key, range.lod, range.slots.clone()))
        .collect()
}

fn walked() -> [usize; 4] {
    WALKED.with(std::cell::Cell::get)
}

fn row_work() -> [usize; 2] {
    ROW_WORK.with(std::cell::Cell::get)
}

/// Selects the camera of `views` on `tasks` with `threads` threads, keeping `rows`.
fn select(
    (instances, meshes): (&Instances, &[MeshSelection]),
    rows: &parking_lot::RwLock<PlacementRows>,
    step: u16,
    tasks: &worldrunner_render_gpu::tasks::RenderTasks,
    threads: usize,
) -> Selection {
    let views = walk(step);
    let mut selection = Selection::default();
    with_placements(
        instances,
        meshes,
        views.eye_millimeters,
        views.fade_eye,
        rows,
        |placements| {
            placements.select_each(&mut [(views.camera, &mut selection)], tasks, threads);
        },
    );
    selection
}

/// Moves the first `count` live placements of the first placement's batch and returns how many
/// slots that batch has allocated and how many of them are live.
fn move_some(instances: &mut Instances, count: usize, to: i64) -> (usize, usize) {
    let first = instances.handles().next().unwrap();
    let (key, _) = instances.location(first).unwrap();
    let handles: Vec<_> = instances
        .handles()
        .filter(|&handle| instances.location(handle).unwrap().0 == key)
        .take(count)
        .collect();
    assert_eq!(handles.len(), count, "the batch has {count} placements");
    for (index, handle) in handles.into_iter().enumerate() {
        let (object, _) = instances.get(handle).unwrap();
        let moved = object.with_transform(SceneTransform {
            // Each further placement goes as far again, so no two share a leaf's bounds.
            position_millimeters: [to * (i64::try_from(index).unwrap() + 1), 2_000, 3_000],
            ..*object.transform()
        });
        instances.set_object(handle, moved).unwrap();
        assert_eq!(
            instances.location(handle).unwrap().0,
            key,
            "a move keeps the batch"
        );
    }
    let batch = &instances.batches[&key];
    (batch.slots().len(), batch.placements().count())
}

/// Moves the first live placement and returns how many slots its batch holds.
/// A move this far, in millimetres, leaves every leaf of the test world.
const FAR: i64 = 10_000_000;

fn move_one(instances: &mut Instances, to: i64) -> usize {
    move_some(instances, 1, to).0
}

#[test]
fn one_moved_placement_refreshes_its_batch_slots_and_rejoins_the_tree_without_a_build() {
    let source = world(3_000, 20, 5);
    let mut instances = Instances::new(&source);
    let meshes = meshes_of(&source);
    let rows = parking_lot::RwLock::default();
    select(
        (&instances, meshes.as_slice()),
        &rows,
        0,
        super::test_hooks::tasks(),
        1,
    );

    let before = walked();
    select(
        (&instances, meshes.as_slice()),
        &rows,
        1,
        super::test_hooks::tasks(),
        1,
    );
    assert_eq!(walked(), before, "a moving camera refreshes no slot");

    let batch_slots = move_one(&mut instances, 1_000);
    assert!(batch_slots > 1, "the batch holds other slots");
    let before = walked();
    select(
        (&instances, meshes.as_slice()),
        &rows,
        2,
        super::test_hooks::tasks(),
        1,
    );
    let after = walked();
    assert_eq!(
        after[0] - before[0],
        1,
        "the moved slot is walked, and no other slot of any batch"
    );
    assert_eq!(
        after[1], before[1],
        "the moved slot rejoins the tree; none is built afresh"
    );
}

#[test]
fn placements_moved_out_of_their_leaves_leave_and_rejoin_the_tree_once_each() {
    let source = world(3_000, 20, 5);
    let mut instances = Instances::new(&source);
    let meshes = meshes_of(&source);
    let rows = parking_lot::RwLock::default();
    select(
        (&instances, &meshes),
        &rows,
        0,
        super::test_hooks::tasks(),
        1,
    );

    let before = walked();
    // Ten kilometres away, outside every leaf of the test world.
    move_some(&mut instances, 5, FAR);
    let edited = walked();
    assert_eq!(edited, before, "an edit leaves the tree as it is");
    select(
        (&instances, &meshes),
        &rows,
        1,
        super::test_hooks::tasks(),
        1,
    );
    let after = walked();
    assert_eq!(after[0] - edited[0], 5, "the moved slots alone are walked");
    assert_eq!(
        [after[2] - edited[2], after[3] - edited[3]],
        [5, 5],
        "each slot moved out of its leaf leaves the tree and rejoins it once"
    );
    assert_eq!(after[1], edited[1], "no tree is built afresh");
}

/// The live slots of `key`'s tree whose boxes lie inside their leaf by more
/// than `margin` metres on every side.
fn inner_slots(instances: &Instances, key: BatchKey, margin: f32) -> Vec<usize> {
    use crate::instances::slot_bounds::Node;
    let bounds = instances.batches[&key].bounds.read();
    let tree = bounds.tree();
    let stride = tree.stride();
    let mut inner = Vec::new();
    let mut stack: Vec<usize> = tree.root().into_iter().collect();
    while let Some(index) = stack.pop() {
        match tree.node(index) {
            Node::Inner { children, .. } => stack.extend(children),
            Node::Leaf {
                bounds: [low, high],
                slots,
                boxes,
            } => {
                for (&slot, boxes) in slots.iter().zip(boxes.chunks_exact(stride)) {
                    let inside = boxes.iter().all(|[min, max]| {
                        min.cmpgt(low + margin).all() && max.cmplt(high - margin).all()
                    });
                    if inside {
                        inner.push(slot as usize);
                    }
                }
            }
        }
    }
    inner
}

/// Moves the placement at `position` of batch `key` by `step` millimetres along x.
fn nudge(instances: &mut Instances, key: BatchKey, position: usize, step: i64) {
    let handle = instances
        .handles()
        .find(|&handle| instances.location(handle).unwrap() == (key, position))
        .unwrap();
    let (object, _) = instances.get(handle).unwrap();
    let mut transform = *object.transform();
    transform.position_millimeters[0] += step;
    instances
        .set_object(handle, object.with_transform(transform))
        .unwrap();
}

#[test]
fn small_moves_inside_a_leaf_update_the_tree_in_place_and_count_no_change() {
    let source = world(3_000, 20, 5);
    let mut instances = Instances::new(&source);
    let meshes = meshes_of(&source);
    let rows = parking_lot::RwLock::default();
    select(
        (&instances, &meshes),
        &rows,
        0,
        super::test_hooks::tasks(),
        1,
    );
    let first = instances.handles().next().unwrap();
    let (key, _) = instances.location(first).unwrap();
    let inner = inner_slots(&instances, key, 0.01);
    assert!(inner.len() >= 5, "the batch has slots inside their leaves");
    // Each frame moves the same slots a millimetre there and back, far more moves in all than
    // the tree has slots, so moves that counted would build the tree afresh.
    let live = instances.batches[&key].placements().count();
    for frame in 1..=u16::try_from(live).unwrap() {
        let before = walked();
        for &position in &inner[..5] {
            nudge(
                &mut instances,
                key,
                position,
                if frame % 2 == 1 { 1 } else { -1 },
            );
        }
        assert_eq!(walked()[3], before[3], "an edit takes no slot out");
        select(
            (&instances, &meshes),
            &rows,
            frame,
            super::test_hooks::tasks(),
            1,
        );
        let after = walked();
        assert_eq!(
            after[0] - before[0],
            5,
            "frame {frame} walks the moved slots"
        );
        assert_eq!(
            [after[1], after[2], after[3]],
            [before[1], before[2], before[3]],
            "frame {frame}: no build, insert or removal"
        );
    }

    let before = walked();
    nudge(&mut instances, key, inner[0], 50_000_000);
    select(
        (&instances, &meshes),
        &rows,
        0,
        super::test_hooks::tasks(),
        1,
    );
    let after = walked();
    assert_eq!(
        [
            after[1] - before[1],
            after[2] - before[2],
            after[3] - before[3]
        ],
        [0, 1, 1],
        "a move out of its leaf leaves the tree and rejoins it once"
    );
}

#[test]
fn a_tree_is_built_afresh_once_its_moves_outnumber_half_its_slots() {
    let source = world(3_000, 20, 5);
    let mut instances = Instances::new(&source);
    let meshes = meshes_of(&source);
    let rows = parking_lot::RwLock::default();
    select(
        (&instances, &meshes),
        &rows,
        0,
        super::test_hooks::tasks(),
        1,
    );
    let (_, live) = move_some(&mut instances, 0, 0);
    // A move out of its leaf counts twice, as the slot leaves the tree and rejoins it, both in
    // the refresh. A refresh builds afresh once the changes made before it exceed the slots
    // built: after N moves 2 * (N - 1) changes precede the N-th refresh.
    let moves = live.max(16) / 2 + 2;
    for frame in 1..=moves {
        // Each move goes further than the last, so it leaves the leaf the previous one joined.
        move_one(&mut instances, FAR * i64::try_from(frame).unwrap());
        let before = walked();
        select(
            (&instances, &meshes),
            &rows,
            u16::try_from(frame).unwrap(),
            super::test_hooks::tasks(),
            1,
        );
        let after = walked();
        let built = after[1] - before[1];
        assert_eq!(
            built,
            usize::from(frame == moves),
            "frame {frame} of {moves}"
        );
        let expected = if frame == moves { live } else { 1 };
        assert_eq!(after[0] - before[0], expected, "frame {frame} walks");
    }
}

#[test]
fn one_moved_placement_derives_the_rows_of_its_batch_alone() {
    let source = world(3_000, 20, 5);
    let mut instances = Instances::new(&source);
    let meshes = meshes_of(&source);
    let rows = parking_lot::RwLock::default();
    let slots: usize = instances
        .batches
        .values()
        .map(|batch| batch.slots().len())
        .sum();

    let before = row_work();
    select(
        (&instances, meshes.as_slice()),
        &rows,
        0,
        super::test_hooks::tasks(),
        1,
    );
    assert_eq!(
        row_work()[0] - before[0],
        slots,
        "the first frame derives every row"
    );

    let before = row_work();
    select(
        (&instances, meshes.as_slice()),
        &rows,
        1,
        super::test_hooks::tasks(),
        1,
    );
    assert_eq!(row_work()[0], before[0], "a moving camera derives no row");

    let batch_slots = move_one(&mut instances, 1_000);
    assert!(
        batch_slots < slots / 10,
        "the world spreads over many batches"
    );
    let before = row_work();
    let kept = select(
        (&instances, meshes.as_slice()),
        &rows,
        2,
        super::test_hooks::tasks(),
        1,
    );
    assert_eq!(
        row_work()[0] - before[0],
        batch_slots,
        "only the edited batch's flags are derived again"
    );
    let fresh = select(
        (&instances, meshes.as_slice()),
        &parking_lot::RwLock::default(),
        2,
        super::test_hooks::tasks(),
        1,
    );
    assert_eq!(
        ranges(&kept),
        ranges(&fresh),
        "kept rows select as fresh ones do"
    );
    assert_eq!(kept.stats, fresh.stats);
}

#[test]
fn the_calling_thread_selects_no_chunk_while_the_pool_does() {
    let source = world(3_000, 20, 5);
    let instances = Instances::new(&source);
    let meshes = meshes_of(&source);
    let rows = parking_lot::RwLock::default();
    for (tasks, threads) in super::test_hooks::pools().iter().zip([1, 2, 8]) {
        let before = row_work();
        select((&instances, &meshes), &rows, 0, tasks, threads);
        assert_eq!(
            row_work()[1],
            before[1],
            "{threads} streams run on the pool while the caller waits"
        );
    }
}
