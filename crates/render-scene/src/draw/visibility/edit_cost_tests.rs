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

fn walked() -> [usize; 2] {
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

/// Moves the first live placement and returns how many slots its batch holds.
fn move_one(instances: &mut Instances, to: i64) -> usize {
    let edits: Vec<u64> = instances
        .batches
        .values()
        .map(crate::instances::batch::InstanceBatch::edits)
        .collect();
    let handle = instances.handles().next().unwrap();
    let (object, _) = instances.get(handle).unwrap();
    let moved = object.with_transform(SceneTransform {
        position_millimeters: [to, 2_000, 3_000],
        ..*object.transform()
    });
    instances.set_object(handle, moved).unwrap();
    let changed: Vec<usize> = instances
        .batches
        .values()
        .zip(&edits)
        .filter(|(batch, before)| batch.edits() != **before)
        .map(|(batch, _)| batch.slots().len())
        .collect();
    assert_eq!(changed.len(), 1, "a move edits one batch");
    changed[0]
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
        batch_slots,
        "the edited batch's slots are walked, and no other batch's"
    );
    assert_eq!(
        after[1], before[1],
        "the moved slot rejoins the tree; none is built afresh"
    );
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
