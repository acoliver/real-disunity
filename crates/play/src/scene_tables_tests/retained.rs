use super::*;
use worldrunner_scene_viewer::RetainedUpdate;

fn scene_object(
    update: &FrameUpdate,
    identity: ObjectId,
) -> Option<worldrunner_render_plan::SceneObject> {
    update.edits.iter().find_map(|edit| match edit {
        SceneObjectEdit::Add { id, object } | SceneObjectEdit::Replace { id, object }
            if *id == identity =>
        {
            Some(*object)
        }
        _ => None,
    })
}

#[test]
fn unchanged_objects_are_not_prepared_again_and_emit_no_scene_edits() {
    let objects = [
        object(1, 100, at(0.0, 0.0, 0.0)),
        object(2, 100, at(2.0, 0.0, 0.0)),
    ];
    let content = content(&[100]);
    let mut tables = SceneTables::new().unwrap();
    let first = update(&mut tables, &objects, &content);
    let second = update(&mut tables, &objects, &content);

    assert_eq!(first.prepared_objects, 2);
    assert_eq!(second.prepared_objects, 0);
    assert!(second.edits.is_empty());
}

#[test]
fn a_transform_edit_prepares_only_that_object_and_matches_a_fresh_scene() {
    let initial = [
        object(1, 100, at(0.0, 0.0, 0.0)),
        object(2, 100, at(2.0, 0.0, 0.0)),
    ];
    let revised = [object(1, 100, at(1.0, 0.0, 0.0)), initial[1].clone()];
    let content = content(&[100]);
    let mut retained = SceneTables::new().unwrap();
    update(&mut retained, &initial, &content);
    let edit = update(&mut retained, &revised, &content);
    let mut fresh = SceneTables::new().unwrap();
    let expected = update(&mut fresh, &revised, &content);

    assert_eq!(edit.prepared_objects, 1);
    assert_eq!(edit.edits.len(), 1);
    assert_eq!(
        scene_object(&edit, ObjectId(0)),
        scene_object(&expected, ObjectId(0))
    );
}

#[test]
fn a_material_edit_prepares_only_that_object_and_matches_a_fresh_scene() {
    let initial = [
        object(1, 100, at(0.0, 0.0, 0.0)),
        object(2, 100, at(2.0, 0.0, 0.0)),
    ];
    let mut revised = initial.clone();
    let mut slots = revised[0].slots.to_vec();
    slots[0].texture = 20;
    revised[0].slots = slots.into();
    let mut content = content(&[100]);
    content.textures.insert(20, texture(64));
    let mut retained = SceneTables::new().unwrap();
    update(&mut retained, &initial, &content);
    let edit = update(&mut retained, &revised, &content);
    let mut fresh = SceneTables::new().unwrap();
    let expected = update(&mut fresh, &revised, &content);

    assert_eq!(edit.prepared_objects, 1);
    assert_eq!(edit.edits.len(), 1);
    assert_eq!(
        scene_object(&edit, ObjectId(0)),
        scene_object(&expected, ObjectId(0))
    );
}

#[test]
fn a_visibility_edit_removes_only_the_missing_object() {
    let initial = [
        object(1, 100, at(0.0, 0.0, 0.0)),
        object(2, 100, at(2.0, 0.0, 0.0)),
    ];
    let content = content(&[100]);
    let mut retained = SceneTables::new().unwrap();
    update(&mut retained, &initial, &content);
    let edit = update(&mut retained, &initial[1..], &content);

    assert_eq!(edit.prepared_objects, 0);
    assert!(matches!(edit.edits.as_slice(), [SceneObjectEdit::Remove(id)] if *id == ObjectId(0)));
}

#[test]
fn clearing_a_shared_mesh_removes_only_its_draws_until_replacement() {
    use crate::scene_census::LeftOut;

    let mut tables = SceneTables::new().unwrap();
    let mut shown = content(&[100, 101]);
    let objects = [
        object(1, 100, at(0., 0., 0.)),
        object(2, 101, at(1., 0., 0.)),
        object(3, 101, at(2., 0., 0.)),
    ];
    let first = update(&mut tables, &objects, &shown);
    let ids = adds(&first);
    let handle = mesh_of(&first, ids[1]);
    assert_eq!(mesh_of(&first, ids[2]), handle);
    assert_ne!(mesh_of(&first, ids[0]), handle);

    // PlayerMeshes drops empty generations without reporting replacement data.
    shown.meshes.remove(&101);
    let cleared = update(&mut tables, &objects, &shown);
    assert_eq!(removes(&cleared), ids[1..]);
    assert_eq!(cleared.edits.len(), 2);
    assert!(sends_no_resources(&cleared));
    assert!(cleared.skipped.is_empty());
    assert!(
        cleared.prepared_objects <= 2,
        "the unrelated draw stays cached"
    );
    assert_eq!(tables.census().drawn, 1);
    assert_eq!(tables.census().left_out[&LeftOut::MeshNotArrived], 2);

    let empty = update(&mut tables, &objects, &shown);
    assert!(empty.edits.is_empty());
    assert!(sends_no_resources(&empty));
    assert_eq!(tables.census().drawn, 1);
    assert_eq!(tables.census().left_out[&LeftOut::MeshNotArrived], 2);

    shown.meshes.insert(101, mesh(3000));
    let mut changed = Changes::default();
    changed.meshes.insert(101);
    let restored = tables.update(&objects, &shown, &changed);
    assert_eq!(restored.prepared_objects, 2);
    assert_eq!(tables.census().drawn, 3);
    assert!(tables.census().left_out.is_empty());
    assert_restored_draws(restored, handle, &shown.meshes[&101]);
}

fn assert_restored_draws(restored: FrameUpdate, handle: u32, expected: &SceneMesh) {
    use worldrunner_scene_viewer::RetainedUpdate;

    let updates = restored.into_updates();
    let [
        RetainedUpdate::ReplaceMesh {
            handle: replaced,
            mesh,
        },
        RetainedUpdate::Objects(edits),
    ] = updates.as_slice()
    else {
        panic!("expected a single mesh replacement before the object edits: {updates:?}");
    };
    assert_eq!(replaced.raw(), handle);
    assert_eq!(mesh, expected);
    assert_eq!(edits.len(), 2);
    for edit in edits {
        assert!(
            matches!(edit, SceneObjectEdit::Add { object, .. } if object.mesh().raw() == handle)
        );
    }
}

#[test]
fn moving_an_object_while_clearing_its_mesh_removes_the_old_draw() {
    let mut tables = SceneTables::new().unwrap();
    let mut shown = content(&[100]);
    let before = [object(7, 100, at(0., 0., 0.))];
    let id = adds(&update(&mut tables, &before, &shown))[0];
    shown.meshes.remove(&100);
    let moved = [object(7, 100, at(5., 0., 0.))];
    let cleared = update(&mut tables, &moved, &shown);
    assert_eq!(removes(&cleared), [id]);
    assert_eq!(cleared.edits.len(), 1);
    assert!(sends_no_resources(&cleared));
    let mut fresh = SceneTables::new().unwrap();
    update(&mut fresh, &moved, &shown);
    assert_eq!(tables.census().drawn, fresh.census().drawn);
    assert_eq!(tables.census().left_out, fresh.census().left_out);
}

#[test]
fn a_released_table_removes_what_it_sent_and_sends_it_again_from_the_start() {
    let mut objects = [object(1, 100, at(0.0, 0.0, 0.0))];
    let mut slots = objects[0].slots.to_vec();
    slots[0].texture = 20;
    objects[0].slots = slots.into();
    let mut content = content(&[100]);
    content.textures.insert(20, texture(64));
    let mut tables = SceneTables::new().unwrap();
    let first = update(&mut tables, &objects, &content);
    assert!(first.append.is_some());

    let released = tables.release(Vec::new()).unwrap();
    let [
        RetainedUpdate::Objects(edits),
        RetainedUpdate::Resources { resources, meshes },
    ] = released.as_slice()
    else {
        panic!("a removal of the object and a reset of the tables: {released:?}");
    };
    assert!(matches!(
        edits.as_slice(),
        [SceneObjectEdit::Remove(ObjectId(0))]
    ));
    assert_eq!(
        resources.textures().len(),
        1,
        "only the white texture stays"
    );
    assert_eq!(
        resources.materials().len(),
        1,
        "only the white material stays"
    );
    assert!(meshes.is_empty());
    assert!(
        tables.release(Vec::new()).unwrap().is_empty(),
        "a table that holds nothing sends nothing"
    );

    let again = update(&mut tables, &objects, &content);
    let append = again.append.as_ref().expect("everything is sent again");
    assert_eq!((append.meshes.len(), append.textures.len()), (1, 1));
    assert_eq!(
        again.edits.len(),
        1,
        "the object returns under a fresh ID, never a reused one"
    );
    assert!(scene_object(&again, ObjectId(1)).is_some());
}
