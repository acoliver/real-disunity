//! A prefab field that names a component of another prefab's root, or that root itself,
//! plans that prefab as an asset and refers to it by asset index.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};

use serde_json::{Value as Json, json};
use worldrunner_unity_import::player_resources::{
    ResourceAsset, ResourcesPlan, plan_player_resources,
};
use worldrunner_unity_serialized::{
    ClassId,
    object::PPtr,
    script_data::{FieldType, ScriptField, ScriptLayouts, ScriptType},
    write::{ObjectData, ObjectWriter},
};

const TYPES: [ClassId; 6] = [
    ClassId::RESOURCE_MANAGER,
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::RECT_TRANSFORM,
    ClassId::MONO_BEHAVIOUR,
    ClassId::MONO_SCRIPT,
];

/// Objects of `resources.assets`, by path ID:
/// 10 Holder (root) with transform 11 and script 14, whose fields name 24 (the script of
/// Target's root), 31 (the rect transform of Panel's root), 40 (Bare, a root game object)
/// 23 (the transform of Target's child 22) and 41 (the transform of Bare's root);
/// 20 Target (root) with transform 21, script 24 naming Holder's script 14, and child 22;
/// 30 Panel (root) with rect transform 31; 40 Bare (root) with transform 41;
/// 16 and 17 are the scripts of Holder and Target.
fn resource_manager(entries: &[(&str, i64)]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(i32::try_from(entries.len()).unwrap());
    for &(path, id) in entries {
        w.string(path).unwrap().pptr(ptr(1, id));
    }
    w.i32(0);
    w.finish()
}

fn game_object(name: &str, components: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptrs(components)
        .unwrap()
        .u32(5)
        .string(name)
        .unwrap()
        .u16(0)
        .u8(1);
    w.finish()
}

fn transform_fields(game_object: i64, father: PPtr, children: &[PPtr]) -> ObjectWriter {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, game_object)).floats(&[0.0, 0.0, 0.0, 1.0]);
    w.floats(&[0.0; 3]).floats(&[1.0; 3]);
    w.pptrs(children).unwrap().pptr(father);
    w
}

fn transform(game_object: i64, father: PPtr, children: &[PPtr]) -> Vec<u8> {
    transform_fields(game_object, father, children).finish()
}

fn rect_transform(game_object: i64) -> Vec<u8> {
    let mut w = transform_fields(game_object, ptr(0, 0), &[]);
    w.floats(&[0.0; 2]).floats(&[1.0; 2]).floats(&[0.0; 2]);
    w.floats(&[100.0; 2]).floats(&[0.5; 2]);
    w.finish()
}

fn script(class: &str) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string(class).unwrap().i32(0).bytes(&[0; 16]);
    w.string(class)
        .unwrap()
        .string("Example")
        .unwrap()
        .string("Example.Game.dll")
        .unwrap();
    w.finish()
}

fn behaviour(owner: i64, script: i64, targets: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, owner))
        .u8(1)
        .align()
        .pptr(ptr(0, script))
        .string("")
        .unwrap();
    for &target in targets {
        w.pptr(target);
    }
    w.finish()
}

fn layouts() -> ScriptLayouts {
    let object = |name: &str| ScriptField {
        name: name.to_owned(),
        ty: FieldType::Object("UnityEngine.Object".to_owned()),
    };
    ScriptLayouts::new(vec![
        ScriptType {
            key: "Example.Game:Example.Holder".to_owned(),
            value_type: false,
            fields: vec![
                object("behaviour"),
                object("rect"),
                object("root"),
                object("child"),
                object("transform"),
            ],
        },
        ScriptType {
            key: "Example.Game:Example.Target".to_owned(),
            value_type: false,
            fields: vec![object("holder")],
        },
    ])
}

fn objects() -> Vec<ObjectData> {
    let on = |id, class, data| object(&TYPES, id, class, data);
    let holder_fields = [ptr(0, 24), ptr(0, 31), ptr(0, 40), ptr(0, 23), ptr(0, 41)];
    vec![
        on(
            10,
            ClassId::GAME_OBJECT,
            game_object("Holder", &[ptr(0, 11), ptr(0, 14)]),
        ),
        on(11, ClassId::TRANSFORM, transform(10, ptr(0, 0), &[])),
        on(
            14,
            ClassId::MONO_BEHAVIOUR,
            behaviour(10, 16, &holder_fields),
        ),
        on(16, ClassId::MONO_SCRIPT, script("Holder")),
        on(17, ClassId::MONO_SCRIPT, script("Target")),
        on(
            20,
            ClassId::GAME_OBJECT,
            game_object("Target", &[ptr(0, 21), ptr(0, 24)]),
        ),
        on(
            21,
            ClassId::TRANSFORM,
            transform(20, ptr(0, 0), &[ptr(0, 23)]),
        ),
        on(
            22,
            ClassId::GAME_OBJECT,
            game_object("Child", &[ptr(0, 23)]),
        ),
        on(23, ClassId::TRANSFORM, transform(22, ptr(0, 21), &[])),
        on(
            24,
            ClassId::MONO_BEHAVIOUR,
            behaviour(20, 17, &[ptr(0, 14)]),
        ),
        on(
            30,
            ClassId::GAME_OBJECT,
            game_object("Panel", &[ptr(0, 31)]),
        ),
        on(31, ClassId::RECT_TRANSFORM, rect_transform(30)),
        on(40, ClassId::GAME_OBJECT, game_object("Bare", &[ptr(0, 41)])),
        on(41, ClassId::TRANSFORM, transform(40, ptr(0, 0), &[])),
    ]
}

fn planned(container: &[(&str, i64)]) -> (tempfile::TempDir, ResourcesPlan) {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "globalgamemanagers",
        &TYPES,
        Some([7; 16]),
        vec![object(
            &TYPES,
            1,
            ClassId::RESOURCE_MANAGER,
            resource_manager(container),
        )],
        &["resources.assets"],
    );
    write_file(
        dir.path(),
        "resources.assets",
        &TYPES,
        Some([7; 16]),
        objects(),
        &[],
    );
    let plan = plan_player_resources(dir.path(), &layouts(), &dir.path().join("out")).unwrap();
    (dir, plan)
}

/// The fields of the script component of the prefab planned as asset `index`.
fn script_fields(dir: &tempfile::TempDir, plan: &ResourcesPlan, index: usize) -> Json {
    let ResourceAsset::Prefab { plan: file, .. } = &plan.assets[index] else {
        panic!("asset {index} is not a prefab: {:?}", plan.assets[index])
    };
    let bytes = std::fs::read(dir.path().join("out").join(file)).unwrap();
    let scene: Json = serde_json::from_slice(&bytes).unwrap();
    let components = scene["objects"][0]["components"].as_array().unwrap();
    let script = components
        .iter()
        .find(|component| {
            component["class"]
                .as_str()
                .is_some_and(|c| c.starts_with("Example."))
        })
        .unwrap_or_else(|| panic!("no script component: {components:?}"));
    script["fields"].clone()
}

fn prefab_names(plan: &ResourcesPlan) -> Vec<&str> {
    plan.assets
        .iter()
        .map(|asset| match asset {
            ResourceAsset::Prefab { name, .. } => name.as_str(),
            other => panic!("not a prefab: {other:?}"),
        })
        .collect()
}

#[test]
fn a_field_naming_a_root_script_component_plans_that_prefab() {
    let (dir, plan) = planned(&[("prefabs/holder", 10)]);
    let fields = script_fields(&dir, &plan, 0);
    assert_eq!(fields["behaviour"], json!({"$asset": 1}), "{fields}");
    assert_eq!(prefab_names(&plan)[1], "Target");
}

#[test]
fn a_field_naming_a_root_rect_transform_plans_that_prefab() {
    let (dir, plan) = planned(&[("prefabs/holder", 10)]);
    let fields = script_fields(&dir, &plan, 0);
    assert_eq!(fields["rect"], json!({"$asset": 2}), "{fields}");
    assert_eq!(prefab_names(&plan)[2], "Panel");
}

#[test]
fn prefabs_listed_in_the_container_are_reused_by_component_references() {
    let (dir, plan) = planned(&[("prefabs/target", 20), ("prefabs/holder", 10)]);
    // Target's field names Holder's script component; Holder's names Target's.
    assert_eq!(
        script_fields(&dir, &plan, 0)["holder"],
        json!({"$asset": 1})
    );
    assert_eq!(
        script_fields(&dir, &plan, 1)["behaviour"],
        json!({"$asset": 0})
    );
}

#[test]
fn a_field_naming_an_unlisted_root_game_object_plans_that_prefab() {
    let (dir, plan) = planned(&[("prefabs/holder", 10)]);
    let fields = script_fields(&dir, &plan, 0);
    assert_eq!(fields["root"], json!({"$asset": 3}), "{fields}");
    assert_eq!(prefab_names(&plan)[3], "Bare");
}

#[test]
fn a_field_naming_a_root_transform_plans_that_prefab_once() {
    let (dir, plan) = planned(&[("prefabs/holder", 10)]);
    let fields = script_fields(&dir, &plan, 0);
    assert_eq!(fields["transform"], fields["root"], "{fields}");
    assert_eq!(fields["transform"], json!({"$asset": 3}), "{fields}");
    assert_eq!(plan.assets.len(), 4);
}

#[test]
fn prefabs_that_reference_each_other_plan_once_each() {
    let (dir, plan) = planned(&[("prefabs/holder", 10)]);
    assert_eq!(prefab_names(&plan), ["Holder", "Target", "Panel", "Bare"]);
    assert_eq!(
        script_fields(&dir, &plan, 1)["holder"],
        json!({"$asset": 0})
    );
    let (_dir, both) = planned(&[("prefabs/holder", 10), ("prefabs/target", 20)]);
    assert_eq!(prefab_names(&both), ["Holder", "Target", "Panel", "Bare"]);
}

#[test]
fn a_field_naming_a_component_of_a_child_keeps_its_difference() {
    let (dir, plan) = planned(&[("prefabs/holder", 10)]);
    let fields = script_fields(&dir, &plan, 0);
    assert_eq!(fields["child"], Json::Null, "{fields}");
    let line = "prefab Holder: Holder.Example.Holder.child: references object 23 of file 0, which the plan does not hold";
    assert!(
        plan.differences.contains(&line.to_owned()),
        "{:?}",
        plan.differences
    );
}
