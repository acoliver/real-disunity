//! Cameras of a player's prefabs that draw into a render texture: the plan camera names the
//! render texture's asset index, the same asset every other reference to it meets, and a target
//! the plan cannot hold leaves the camera on the screen and is listed.

use std::path::Path;

use serde_json::Value as Json;
use worldrunner_unity_import::player_resources::{
    ResourceAsset, ResourcesPlan, plan_player_resources,
};
use worldrunner_unity_serialized::{
    ClassId, External, SerializedType,
    object::PPtr,
    script_data::ScriptLayouts,
    write::{FileContents, ObjectData, ObjectWriter},
};

const TYPES: [ClassId; 5] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::RESOURCE_MANAGER,
    ClassId::CAMERA,
    ClassId::RENDER_TEXTURE,
];

fn ptr(file_id: i32, path_id: i64) -> PPtr {
    PPtr { file_id, path_id }
}

fn object(path_id: i64, class_id: ClassId, data: Vec<u8>) -> ObjectData {
    let type_index = TYPES.iter().position(|&c| c == class_id).unwrap();
    ObjectData {
        path_id,
        type_index: i32::try_from(type_index).unwrap(),
        data,
    }
}

fn write_file(dir: &Path, name: &str, objects: Vec<ObjectData>, externals: &[&str]) {
    let class = |class_id: ClassId| SerializedType {
        class_id,
        stripped: false,
        script_type_index: -1,
        script_id: None,
        old_type_hash: [0; 16],
        type_tree: None,
        dependencies: Vec::new(),
        script_class: None,
    };
    let contents = FileContents {
        version: 22,
        big_endian: false,
        unity_version: "6000.3.15f1".into(),
        target_platform: 19,
        type_trees: false,
        types: TYPES.into_iter().map(class).collect(),
        objects,
        scripts: Vec::new(),
        externals: externals
            .iter()
            .map(|path| External {
                guid: [0; 16],
                kind: 0,
                path: (*path).into(),
            })
            .collect(),
        ref_types: Vec::new(),
        user_information: String::new(),
    };
    std::fs::write(dir.join(name), contents.write().unwrap()).unwrap();
}

fn game_object(name: &str, components: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptrs(components).unwrap().u32(0).string(name).unwrap();
    w.u16(0).u8(1);
    w.finish()
}

fn transform(game_object: i64) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, game_object)).floats(&[0.0, 0.0, 0.0, 1.0]);
    w.floats(&[0.0; 3]).floats(&[1.0; 3]);
    w.pptrs(&[]).unwrap().pptr(ptr(0, 0));
    w.finish()
}

/// A solid-color, standard-projection camera of game object `owner` drawing into `target`.
fn camera(owner: i64, target: PPtr) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, owner))
        .u8(1)
        .align()
        .u32(2)
        .floats(&[0.25, 0.5, 0.75, 1.0])
        .i32(1);
    w.i32(2).i32(200).floats(&[0.005, 16.0, 10.0, 50.0]).i32(5);
    w.floats(&[2.0, 11.0, 0.25, 0.5, 36.0, 24.0, 0.1, -0.1]);
    w.floats(&[0.0, 0.0, 1.0, 1.0])
        .floats(&[0.5, 500.0, 50.0])
        .u8(1)
        .align()
        .f32(5.0);
    w.f32(0.0).u32(u32::MAX).i32(-1).pptr(target).i32(0).i32(2);
    w.bytes(&[1, 0, 1, 0, 1]).align().f32(0.022).f32(0.064);
    w.finish()
}

/// A 512x256 render texture `name`, as the player serializes one.
fn render_texture(name: &str) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string(name).unwrap().align();
    w.i32(0).i32(512).i32(256).i32(4).i32(-1).i32(90).i32(8);
    w.bytes(&[0, 1, 0, 0, 0, 0, 1, 0]);
    w.i32(1).i32(8).f32(0.0).i32(0).i32(1).i32(2);
    w.i32(2).i32(1).i32(2);
    w.finish()
}

fn resource_manager(entries: &[(&str, i64)]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(i32::try_from(entries.len()).unwrap());
    for &(path, target) in entries {
        w.string(path).unwrap().pptr(ptr(1, target));
    }
    w.i32(0);
    w.finish()
}

/// A prefab `name` at `id` with a transform and a camera drawing into `target`.
fn prefab(id: i64, name: &str, target: PPtr) -> Vec<ObjectData> {
    vec![
        object(
            id,
            ClassId::GAME_OBJECT,
            game_object(name, &[ptr(0, id + 1), ptr(0, id + 2)]),
        ),
        object(id + 1, ClassId::TRANSFORM, transform(id)),
        object(id + 2, ClassId::CAMERA, camera(id, target)),
    ]
}

/// A listed render texture "Minimap Target" (path 2), a "Minimap Camera" prefab drawing into it,
/// and a "Lost Camera" prefab drawing into an object the file does not hold.
fn plan() -> (tempfile::TempDir, ResourcesPlan) {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "globalgamemanagers",
        vec![object(
            1,
            ClassId::RESOURCE_MANAGER,
            resource_manager(&[
                ("ui/minimap", 2),
                ("cameras/minimap", 10),
                ("cameras/lost", 20),
            ]),
        )],
        &["resources.assets"],
    );
    let mut objects = vec![object(
        2,
        ClassId::RENDER_TEXTURE,
        render_texture("Minimap Target"),
    )];
    objects.extend(prefab(10, "Minimap Camera", ptr(0, 2)));
    objects.extend(prefab(20, "Lost Camera", ptr(0, 99)));
    write_file(dir.path(), "resources.assets", objects, &[]);
    let plan = plan_player_resources(
        dir.path(),
        &ScriptLayouts::new(Vec::new()),
        &dir.path().join("out"),
    )
    .unwrap();
    (dir, plan)
}

fn prefab_camera(dir: &tempfile::TempDir, plan: &ResourcesPlan, name: &str) -> Json {
    let file = plan
        .assets
        .iter()
        .find_map(|asset| match asset {
            ResourceAsset::Prefab { name: n, plan } if n == name => Some(plan),
            _ => None,
        })
        .unwrap_or_else(|| panic!("prefab {name}: {:?}", plan.assets));
    let bytes = std::fs::read(dir.path().join("out").join(file)).unwrap();
    let scene: Json = serde_json::from_slice(&bytes).unwrap();
    scene["objects"][0]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|component| component["type"] == "Camera")
        .unwrap_or_else(|| panic!("the camera of {name}: {scene}"))
        .clone()
}

#[test]
fn a_camera_target_texture_plans_as_the_listed_render_texture_asset() {
    let (dir, plan) = plan();
    let listed = plan.entries[0]
        .asset
        .expect("the listed render texture plans");
    let camera = prefab_camera(&dir, &plan, "Minimap Camera");
    assert_eq!(camera["target_texture"], listed, "{camera}");
    assert_eq!(
        serde_json::to_value(&plan.assets[listed]).unwrap()["name"],
        "Minimap Target"
    );
    assert!(
        !plan
            .differences
            .iter()
            .any(|line| line.contains("Minimap Camera")),
        "{:?}",
        plan.differences
    );
}

#[test]
fn a_camera_target_the_plan_cannot_hold_draws_to_the_screen_and_is_listed() {
    let (dir, plan) = plan();
    let camera = prefab_camera(&dir, &plan, "Lost Camera");
    assert!(camera.get("target_texture").is_none(), "{camera}");
    assert!(
        plan.differences
            .iter()
            .any(|line| line.contains("camera target texture") && line.contains("object 99")),
        "{:?}",
        plan.differences
    );
}
