//! How much work a frame does when the camera moves while a placement is edited: which batches
//! and slots the bounds refresh and the batch rows walk, whether a tree is built afresh, and
//! which threads select the views.
use super::large_scene::{walk, world};
use super::select::ROW_WORK;
use super::*;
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

fn row_work() -> [usize; 2] {
    ROW_WORK.with(std::cell::Cell::get)
}

/// Selects the camera of `views` on `tasks` with `threads` threads, keeping `rows`.
fn select(
    (instances, meshes): (&Instances, &[MeshSelection]),
    rows: &parking_lot::RwLock<PlacementRows>,
    step: u16,
    tasks: &worldrunner_jobs::JobSystem,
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

fn move_one(instances: &mut Instances, to: i64) -> usize {
    move_some(instances, 1, to).0
}

#[test]
fn a_moved_placement_derives_the_flags_of_its_slot_alone() {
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
    assert_eq!(row_work()[0], before[0], "rows borrow batch-owned flags");

    let before = row_work();
    select(
        (&instances, meshes.as_slice()),
        &rows,
        1,
        super::test_hooks::tasks(),
        1,
    );
    assert_eq!(row_work()[0], before[0], "a moving camera derives no row");

    let before = row_work();
    let batch_slots = move_one(&mut instances, 1_000);
    assert!(
        batch_slots < slots / 10,
        "the world spreads over many batches"
    );
    let kept = select(
        (&instances, meshes.as_slice()),
        &rows,
        2,
        super::test_hooks::tasks(),
        1,
    );
    assert_eq!(
        row_work()[0] - before[0],
        1,
        "one moved placement derives the flags of one slot"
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
fn a_changed_placement_in_a_large_batch_derives_one_slot() {
    // One mesh with three materials: about 2,000 placements in each batch.
    let source = world(6_000, 1, 5);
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
    let handle = instances.handles().next().unwrap();
    let (key, _) = instances.location(handle).unwrap();
    let (object, _) = instances.get(handle).unwrap();
    let before = row_work();
    instances
        .set_object(handle, object.with_shadow_only(!object.shadow_only()))
        .unwrap();
    assert!(instances.batches[&key].slots().len() > 1_000);

    let kept = select(
        (&instances, meshes.as_slice()),
        &rows,
        1,
        super::test_hooks::tasks(),
        1,
    );
    assert_eq!(row_work()[0] - before[0], 1);
    let fresh = select(
        (&instances, meshes.as_slice()),
        &parking_lot::RwLock::default(),
        1,
        super::test_hooks::tasks(),
        1,
    );
    assert_eq!(ranges(&kept), ranges(&fresh));
    assert_eq!(kept.stats, fresh.stats);
}
