use super::*;

const VECTORS: &str = "_Vectors";
const GAIN: &str = "_Gain";

fn set_gain(world: &mut World, gain: f32) {
    world
        .set_global_property(PropertyValue::Float(GAIN.into(), gain))
        .unwrap();
}

fn take_ui_only(scene: &mut Scene) -> GraphicsSnapshot {
    let snapshot =
        GraphicsSnapshot::take_with_materials(&mut scene.world, [scene.material]).unwrap();
    assert!(snapshot.work.is_empty());
    assert!(snapshot.materials.contains_key(&scene.material));
    assert_eq!(
        snapshot.global.as_ref(),
        Some(scene.world.global_shader_state())
    );
    snapshot
}

#[test]
fn replay_start_moves_the_first_write_copy_into_the_snapshot() {
    let mut scene = Scene::new();
    let before = vec![[1.0; 4], [2.0; 4]];
    scene
        .world
        .set_global_property(PropertyValue::VectorArray(VECTORS.into(), before.clone()))
        .unwrap();
    assert!(take(&mut scene.world).work.is_empty());

    scene.queue();
    let edit = PropertyValue::VectorArray(VECTORS.into(), vec![[3.0; 4]]);
    scene.world.set_global_property(edit.clone()).unwrap();
    let start = scene.world.graphics.global_start.as_ref().unwrap();
    let allocation = start.properties.vector_arrays[0].1.as_ptr();
    assert!(!start.properties.vector_arrays[0].1.is_empty());
    scene.queue();
    let trailing = PropertyValue::VectorArray(VECTORS.into(), vec![[4.0; 4]]);
    scene.world.set_global_property(trailing.clone()).unwrap();

    let snapshot = take(&mut scene.world);
    let draw = OffscreenWork::CameraRender {
        camera: scene.camera,
        target: scene.target,
    };
    assert_eq!(
        snapshot.work.as_slice(),
        &[
            draw.clone(),
            OffscreenWork::SetGlobal(edit),
            draw,
            OffscreenWork::SetGlobal(trailing)
        ]
    );
    let replay = snapshot.global.as_ref().unwrap();
    assert_eq!(replay.properties.vector_array(VECTORS), Some(before));
    assert_eq!(
        scene
            .world
            .global_shader_state()
            .properties
            .vector_array(VECTORS),
        Some(vec![[4.0; 4]])
    );
    assert!(scene.world.graphics.global_start.is_none());
    assert_eq!(
        replay.properties.vector_arrays[0].1.as_ptr(),
        allocation,
        "taking must transfer the saved array allocation without copying it"
    );
}

#[test]
fn ui_only_takes_retain_live_globals_and_keep_held_values_after_edits() {
    let mut scene = Scene::new();
    set_gain(&mut scene.world, 1.0);
    let held = take_ui_only(&mut scene);
    let unchanged = take_ui_only(&mut scene);
    let recorded = scene.frame();

    set_gain(&mut scene.world, 2.0);
    let edited = take_ui_only(&mut scene);
    let edited_again = take_ui_only(&mut scene);
    assert_eq!(
        held.global.as_ref().unwrap().properties.float(GAIN),
        Some(1.0)
    );
    assert_eq!(
        edited.global.as_ref().unwrap().properties.float(GAIN),
        Some(2.0)
    );
    assert!(!held.global.ptr_eq(&edited.global));
    assert!(
        held.global.ptr_eq(&unchanged.global),
        "unchanged UI-only takes must share their live globals"
    );
    assert!(
        held.global.ptr_eq(&recorded.global),
        "work without edits must use the same live cache"
    );
    assert!(
        edited.global.ptr_eq(&edited_again.global),
        "edited live globals must also be retained"
    );
}

#[test]
fn a_cleared_replay_start_cannot_reuse_or_replace_same_generation_live_globals() {
    let mut scene = Scene::new();
    scene.world.set_global_keyword("KEEP", true).unwrap();
    set_gain(&mut scene.world, 1.0);
    assert!(take(&mut scene.world).work.is_empty());
    let held = scene.frame();
    let old_live = held.global.as_ref().unwrap();

    scene.queue();
    scene.world.clear_global_properties();
    set_gain(&mut scene.world, 2.0);
    let cleared = take(&mut scene.world);
    let replay = cleared.global.as_ref().unwrap();
    assert_ne!(
        replay.generation, old_live.generation,
        "clearing the replay start must publish a new global revision"
    );
    assert_eq!(replay.keywords, ["KEEP"]);
    assert!(replay.properties.is_empty());
    assert_eq!(old_live.properties.float(GAIN), Some(1.0));
    assert!(!cleared.global.ptr_eq(&held.global));

    let live = take_ui_only(&mut scene);
    assert_eq!(
        live.global.as_ref().unwrap().properties.float(GAIN),
        Some(2.0)
    );
    assert!(replay.properties.is_empty());
    assert!(
        live.global.ptr_eq(&scene.frame().global),
        "the UI-only take must retain the new live globals independently of the cleared start"
    );
}

#[test]
fn a_cleared_replay_start_never_shares_a_revision_with_earlier_live_globals() {
    let mut scene = Scene::new();
    set_gain(&mut scene.world, 1.0);
    assert!(take(&mut scene.world).work.is_empty());

    let mut live = take(&mut scene.world);
    scene.world.set_global_keyword("LATE", true).unwrap();
    live.include_materials(&scene.world, [scene.material]);
    let live = live.global.as_ref().unwrap();
    assert_eq!(live.keywords, ["LATE"]);

    scene.queue();
    scene.world.clear_global_properties();
    let after_clear = scene.world.global_shader_state().generation;
    let cleared = take(&mut scene.world);
    let replay = cleared.global.as_ref().unwrap();
    assert!(replay.keywords.is_empty());
    assert_ne!(replay.generation, live.generation);
    assert_ne!(replay.generation, after_clear);
}
