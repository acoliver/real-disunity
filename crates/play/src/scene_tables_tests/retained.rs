use super::*;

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
    revised[0].slots[0].texture = 20;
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
