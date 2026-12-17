//! A steady frame costs what changed in it. The tables count how many objects an update looked
//! at beyond those that changed, so a frame of a thousand objects with one moved shows a work
//! count of one, not a thousand.
use super::*;
use crate::scene_census::WhiteReason;
use crate::scene_tables::Probes;

const COUNT: usize = 1_000;
const OBJECTS: u64 = COUNT as u64;
const MESHES: u64 = 10;

fn crowd() -> Vec<MeshObjectView> {
    (1..=OBJECTS)
        .map(|id| {
            object(
                id,
                100 + id % MESHES,
                at(f32::from(u16::try_from(id).unwrap()), 0., 0.),
            )
        })
        .collect()
}

fn crowd_content() -> Content {
    let ids: Vec<u64> = (100..100 + MESHES).collect();
    content(&ids)
}

/// A crowd in which every hundredth object wears texture 5 and the rest wear the white one.
fn dressed() -> Vec<MeshObjectView> {
    let mut objects = crowd();
    for view in objects.iter_mut().filter(|view| view.object % 100 == 0) {
        let mut slots = view.slots.to_vec();
        slots[0].texture = 5;
        view.slots = slots.into();
    }
    objects
}

fn work_since(tables: &SceneTables, before: Probes) -> Probes {
    let now = tables.probes();
    Probes {
        slot_scans: now.slot_scans - before.slot_scans,
        lookups: now.lookups - before.lookups,
    }
}

#[test]
fn moving_one_of_a_thousand_objects_prepares_and_edits_only_that_object() {
    let mut objects = crowd();
    let shown = crowd_content();
    let mut tables = SceneTables::new().unwrap();
    update(&mut tables, &objects, &shown);
    objects[500].local_to_world = at(0., 9., 0.);
    let before = tables.probes();
    let next = update(&mut tables, &objects, &shown);
    let work = work_since(&tables, before);
    assert_eq!(next.prepared_objects, 1);
    assert_eq!(next.edits.len(), 1);
    assert!(
        work.slot_scans <= 1,
        "only the moved object's slots are read, read {}",
        work.slot_scans
    );
    assert!(
        work.lookups <= 4,
        "no table lookup for objects that did not change, made {}",
        work.lookups
    );
    assert_eq!(tables.census().drawn, COUNT);
}

#[test]
fn a_frame_that_did_not_change_reads_no_object_slots_and_looks_nothing_up() {
    let objects = crowd();
    let shown = crowd_content();
    let mut tables = SceneTables::new().unwrap();
    update(&mut tables, &objects, &shown);
    let before = tables.probes();
    let next = update(&mut tables, &objects, &shown);
    assert_eq!(
        work_since(&tables, before),
        Probes {
            slot_scans: 0,
            lookups: 0
        }
    );
    assert_eq!(next.prepared_objects, 0);
    assert!(next.edits.is_empty());
    assert_eq!(tables.census().drawn, COUNT);
}

#[test]
fn a_texture_that_changes_prepares_only_the_objects_wearing_it() {
    let objects = dressed();
    let mut shown = crowd_content();
    shown.textures.insert(5, texture(10));
    let mut tables = SceneTables::new().unwrap();
    update(&mut tables, &objects, &shown);
    shown.textures.insert(5, texture(99));
    let changed = Changes {
        textures: BTreeSet::from([5]),
        ..Changes::default()
    };
    let before = tables.probes();
    let next = tables.update(&objects, &shown, &changed);
    let work = work_since(&tables, before);
    assert_eq!(next.prepared_objects, 10);
    assert_eq!(next.replaced_textures.len(), 1);
    assert!(next.edits.is_empty(), "the handles are the same");
    assert_eq!(work.slot_scans, 0, "no object's slots are read again");
    assert!(work.lookups <= 10, "made {} lookups", work.lookups);
}

#[test]
fn a_texture_that_arrives_replaces_only_the_objects_that_waited_for_it() {
    let objects = dressed();
    let mut shown = crowd_content();
    let mut tables = SceneTables::new().unwrap();
    let first = update(&mut tables, &objects, &shown);
    assert_eq!(
        tables.census().last_frame[&WhiteReason::TexelsNotStored],
        10
    );
    assert_eq!(first.prepared_objects, COUNT);
    shown.textures.insert(5, texture(10));
    let arrived = Changes {
        textures: BTreeSet::from([5]),
        ..Changes::default()
    };
    let next = tables.update(&objects, &shown, &arrived);
    assert_eq!(next.prepared_objects, 10);
    assert_eq!(appended_textures(&next), 1);
    assert_eq!(replaces(&next).len(), 10);
    assert!(
        !tables
            .census()
            .last_frame
            .contains_key(&WhiteReason::TexelsNotStored)
    );
}

#[test]
fn a_mesh_that_goes_and_returns_removes_and_adds_back_only_its_objects() {
    let objects = crowd();
    let mut shown = crowd_content();
    let mut tables = SceneTables::new().unwrap();
    update(&mut tables, &objects, &shown);
    let kept = shown.meshes.remove(&103).unwrap();
    let before = tables.probes();
    let gone = update(&mut tables, &objects, &shown);
    assert_eq!(gone.prepared_objects, 100);
    assert_eq!(removes(&gone).len(), 100);
    assert_eq!(tables.census().drawn, 900);
    assert_eq!(work_since(&tables, before).slot_scans, 0);
    let waiting = update(&mut tables, &objects, &shown);
    assert_eq!(
        waiting.prepared_objects, 100,
        "objects without a mesh are tried every frame"
    );
    shown.meshes.insert(103, kept);
    let back = update(&mut tables, &objects, &shown);
    assert_eq!(back.prepared_objects, 100);
    assert_eq!(adds(&back).len(), 100);
    assert_eq!(tables.census().drawn, COUNT);
}

#[test]
fn a_removed_object_is_the_only_edit_and_a_reordered_frame_edits_nothing() {
    let mut objects = crowd();
    let shown = crowd_content();
    let mut tables = SceneTables::new().unwrap();
    update(&mut tables, &objects, &shown);
    let held = tables.placed_id(500).unwrap();
    objects.remove(499);
    let removed = update(&mut tables, &objects, &shown);
    assert_eq!(removes(&removed), vec![held]);
    assert_eq!(removed.edits.len(), 1);
    assert_eq!(removed.prepared_objects, 0);
    assert_eq!(tables.census().drawn, COUNT - 1);
    objects.reverse();
    let reordered = update(&mut tables, &objects, &shown);
    assert!(reordered.edits.is_empty());
    assert_eq!(reordered.prepared_objects, 0);
    assert_eq!(tables.census().drawn, COUNT - 1);
}

#[test]
fn a_renderer_listed_twice_in_one_frame_is_shown_once_as_its_last_listing() {
    let mut tables = SceneTables::new().unwrap();
    let shown = crowd_content();
    let twice = [
        object(0, 100, at(1., 0., 0.)),
        object(0, 100, at(2., 0., 0.)),
    ];
    let first = update(&mut tables, &twice, &shown);
    assert_eq!(adds(&first).len(), 1);
    let again = update(&mut tables, &twice, &shown);
    assert!(again.edits.is_empty());
}
