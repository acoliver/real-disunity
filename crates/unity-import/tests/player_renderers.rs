//! Mesh filters, mesh renderers and skinned mesh renderers in player scenes and prefabs: the
//! renderer settings carry into the plan, a filter's Mesh reference the plan does not hold binds null
//! and is listed once, and a Material reference the plan does not hold binds null and is listed
//! per slot.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};

use serde_json::{Value as Json, json};
use worldrunner_unity_import::{
    plan::PlanComponent,
    player_plan::plan_player_scene,
    player_resources::{ResourceAsset, plan_player_resources},
};
use worldrunner_unity_serialized::{
    ClassId,
    script_data::ScriptLayouts,
    write::{ObjectData, ObjectWriter},
};

#[path = "support/renderer_bytes.rs"]
mod renderer_bytes;
use renderer_bytes::{
    Rig, Settings, distinct, filter_bytes, game_object, mesh_renderer_bytes, skinned_bytes,
    transform,
};

const TYPES: [ClassId; 6] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::MESH_FILTER,
    ClassId::MESH_RENDERER,
    ClassId::SKINNED_MESH_RENDERER,
    ClassId::RESOURCE_MANAGER,
];

fn rig_objects() -> Vec<ObjectData> {
    let mesh = ptr(1, 500);
    let materials = [ptr(1, 600), ptr(0, 0), ptr(1, 601)];
    let none = [ptr(0, 0)];
    vec![
        object(
            &TYPES,
            2,
            ClassId::GAME_OBJECT,
            game_object("Rock", &[ptr(0, 3), ptr(0, 4), ptr(0, 5)]),
        ),
        object(
            &TYPES,
            3,
            ClassId::TRANSFORM,
            transform(2, ptr(0, 0), &[ptr(0, 7)]),
        ),
        object(&TYPES, 4, ClassId::MESH_FILTER, filter_bytes(2, mesh)),
        object(
            &TYPES,
            5,
            ClassId::MESH_RENDERER,
            mesh_renderer_bytes(2, &distinct(), &materials),
        ),
        object(
            &TYPES,
            6,
            ClassId::GAME_OBJECT,
            game_object("Body", &[ptr(0, 7), ptr(0, 8), ptr(0, 9)]),
        ),
        object(&TYPES, 7, ClassId::TRANSFORM, transform(6, ptr(0, 3), &[])),
        object(&TYPES, 8, ClassId::MESH_FILTER, filter_bytes(6, ptr(0, 0))),
        object(
            &TYPES,
            9,
            ClassId::SKINNED_MESH_RENDERER,
            skinned_bytes(
                6,
                &Settings {
                    enabled: true,
                    ..distinct()
                },
                mesh,
                &none,
                &Rig {
                    bones: &[ptr(0, 3), ptr(0, 7), ptr(1, 900)],
                    root_bone: ptr(0, 3),
                },
            ),
        ),
    ]
}

fn assert_rig(components: &[Vec<PlanComponent>], differences: &[String], owner: &str) {
    let [rock, body] = components else {
        panic!("two objects: {components:?}")
    };
    let [PlanComponent::MeshFilter { mesh: None }, mesh_renderer] = &rock[..] else {
        panic!("a filter and a renderer on the rock: {rock:?}")
    };
    let expected = json!({
        "type": "MeshRenderer", "enabled": false, "receive_shadows": false,
        "dynamic_occludee": false, "static_shadow_caster": true, "shadow_casting_mode": 3,
        "motion_vector_mode": 2, "light_probe_usage": 2, "reflection_probe_usage": 3,
        "rendering_layer_mask": 0xF0F0, "renderer_priority": -4, "sorting_layer_id": 0,
        "sorting_order": 7, "materials": [null, null, null]
    });
    assert_eq!(serde_json::to_value(mesh_renderer).unwrap(), expected);
    let [PlanComponent::MeshFilter { mesh: None }, skinned] = &body[..] else {
        panic!("a filter and a skinned renderer on the body: {body:?}")
    };
    let mut skin = expected.clone();
    skin["type"] = json!("SkinnedMeshRenderer");
    skin["enabled"] = json!(true);
    skin["materials"] = json!([null]);
    skin["quality"] = json!(4);
    skin["update_when_offscreen"] = json!(true);
    skin["mesh"] = Json::Null;
    skin["bones"] = json!([0, 1, null]);
    skin["root_bone"] = json!(0);
    assert_eq!(serde_json::to_value(skinned).unwrap(), skin);
    let mut listed = differences.to_vec();
    listed.sort();
    let name = |what: &str, who: &str| format!("{owner}{who}: {what}");
    let mut wanted = vec![
        name(
            "MeshFilter mesh references object 500 of file 1, which the plan does not hold",
            "Rock",
        ),
        name(
            "MeshRenderer material 0 references object 600 of file 1, which the plan does not hold",
            "Rock",
        ),
        name(
            "MeshRenderer material 2 references object 601 of file 1, which the plan does not hold",
            "Rock",
        ),
        name(
            "SkinnedMeshRenderer mesh references object 500 of file 1, which the plan does not hold",
            "Body",
        ),
        name(
            "SkinnedMeshRenderer bone 2 references an object outside the planned hierarchy",
            "Body",
        ),
    ];
    wanted.sort();
    assert_eq!(listed, wanted);
}

#[test]
fn a_scene_plans_mesh_filters_and_renderers_with_their_settings() {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "level0",
        &TYPES,
        None,
        rig_objects(),
        &["sharedassets0.assets"],
    );
    let layouts = ScriptLayouts::new(Vec::new());
    let plan = plan_player_scene(dir.path(), "level0", &layouts).unwrap();
    let components: Vec<_> = plan.objects.into_iter().map(|o| o.components).collect();
    assert_rig(&components, &plan.differences, "");
}

fn resource_manager() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(1).string("prefabs/rock").unwrap().pptr(ptr(1, 2));
    w.i32(0);
    w.finish()
}

#[test]
fn a_prefab_plans_mesh_filters_and_renderers_with_their_settings() {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "globalgamemanagers",
        &TYPES,
        None,
        vec![object(
            &TYPES,
            1,
            ClassId::RESOURCE_MANAGER,
            resource_manager(),
        )],
        &["resources.assets"],
    );
    write_file(
        dir.path(),
        "resources.assets",
        &TYPES,
        None,
        rig_objects(),
        &["sharedassets0.assets"],
    );
    let plan = plan_player_resources(
        dir.path(),
        &ScriptLayouts::new(Vec::new()),
        &dir.path().join("out"),
    )
    .unwrap();
    let ResourceAsset::Prefab { plan: file, .. } = &plan.assets[0] else {
        panic!("the rock is a prefab: {:?}", plan.assets[0])
    };
    let bytes = std::fs::read(dir.path().join("out").join(file)).unwrap();
    let scene: Json = serde_json::from_slice(&bytes).unwrap();
    let objects = scene["objects"].as_array().unwrap();
    assert_eq!(objects[0]["components"][1]["type"], "MeshRenderer");
    assert_eq!(objects[0]["components"][1]["sorting_order"], 7);
    assert_eq!(objects[1]["components"][1]["type"], "SkinnedMeshRenderer");
    assert_eq!(objects[1]["components"][1]["quality"], 4);
    let differences = &plan.differences;
    let rock: Vec<_> = differences
        .iter()
        .filter(|d| d.starts_with("prefab Rock:") && d.contains("Mesh"))
        .collect();
    assert_eq!(rock.len(), 5, "{differences:?}");
}

#[test]
fn a_null_mesh_and_null_materials_list_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let objects = vec![
        object(
            &TYPES,
            2,
            ClassId::GAME_OBJECT,
            game_object("Empty", &[ptr(0, 3), ptr(0, 4), ptr(0, 5)]),
        ),
        object(&TYPES, 3, ClassId::TRANSFORM, transform(2, ptr(0, 0), &[])),
        object(&TYPES, 4, ClassId::MESH_FILTER, filter_bytes(2, ptr(0, 0))),
        object(
            &TYPES,
            5,
            ClassId::MESH_RENDERER,
            mesh_renderer_bytes(2, &distinct(), &[ptr(0, 0), ptr(0, 0)]),
        ),
    ];
    write_file(dir.path(), "level0", &TYPES, None, objects, &[]);
    let plan = plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap();
    assert_eq!(plan.differences, Vec::<String>::new());
    let json = serde_json::to_value(&plan.objects[0].components[1]).unwrap();
    assert_eq!(json["materials"], json!([null, null]));
}

#[test]
fn modes_the_engine_does_not_know_fall_back_and_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    let odd = Settings {
        cast_shadows: 9,
        motion_vectors: 9,
        light_probe_usage: 9,
        reflection_probe_usage: 9,
        ..distinct()
    };
    let objects = vec![
        object(
            &TYPES,
            2,
            ClassId::GAME_OBJECT,
            game_object("Odd", &[ptr(0, 3), ptr(0, 5)]),
        ),
        object(&TYPES, 3, ClassId::TRANSFORM, transform(2, ptr(0, 0), &[])),
        object(
            &TYPES,
            5,
            ClassId::MESH_RENDERER,
            mesh_renderer_bytes(2, &odd, &[]),
        ),
    ];
    write_file(dir.path(), "level0", &TYPES, None, objects, &[]);
    let plan = plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap();
    let json = serde_json::to_value(&plan.objects[0].components[0]).unwrap();
    assert_eq!(
        [
            &json["shadow_casting_mode"],
            &json["motion_vector_mode"],
            &json["light_probe_usage"],
            &json["reflection_probe_usage"]
        ],
        [&json!(1), &json!(1), &json!(1), &json!(1)]
    );
    assert_eq!(plan.differences.len(), 4, "{:?}", plan.differences);
    assert!(
        plan.differences
            .iter()
            .all(|d| d.starts_with("Odd: MeshRenderer "))
    );
}

fn quad_objects(rig: &Rig<'_>) -> Vec<ObjectData> {
    let mesh = ptr(1, 10210);
    vec![
        object(
            &TYPES,
            2,
            ClassId::GAME_OBJECT,
            game_object("Quad", &[ptr(0, 3), ptr(0, 4), ptr(0, 5)]),
        ),
        object(&TYPES, 3, ClassId::TRANSFORM, transform(2, ptr(0, 0), &[])),
        object(&TYPES, 4, ClassId::MESH_FILTER, filter_bytes(2, mesh)),
        object(
            &TYPES,
            5,
            ClassId::SKINNED_MESH_RENDERER,
            skinned_bytes(2, &distinct(), mesh, &[], rig),
        ),
    ]
}

fn assert_quad_bindings(scene: &Json, mesh: usize, rig: &Rig<'_>) {
    let objects = scene["objects"].as_array().unwrap();
    assert_eq!(objects.len(), 1);
    let components = objects[0]["components"].as_array().unwrap();
    assert_eq!(components.len(), 2);
    assert_eq!(components[0]["type"], "MeshFilter");
    assert_eq!(components[0]["mesh"], json!(mesh));
    let skin = &components[1];
    assert_eq!(skin["type"], "SkinnedMeshRenderer");
    assert_eq!(skin["mesh"], json!(mesh));
    let (bones, root) = if rig.bones.is_empty() {
        (json!([]), Json::Null)
    } else {
        (json!([0]), json!(0))
    };
    assert_eq!(skin.get("bones"), Some(&bones));
    assert_eq!(skin.get("root_bone"), Some(&root));
}

fn assert_quad_scene(rig: &Rig<'_>) {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "level0",
        &TYPES,
        None,
        quad_objects(rig),
        &["Library/unity default resources"],
    );
    let plan = plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap();
    assert_eq!(plan.differences, Vec::<String>::new());
    let scene = serde_json::to_value(&plan).unwrap();
    assert_eq!(
        scene["assets"],
        json!([{"type": "PrimitiveMesh", "shape": "Quad"}])
    );
    assert_quad_bindings(&scene, 0, rig);
}

fn assert_quad_prefab(rig: &Rig<'_>) {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "globalgamemanagers",
        &TYPES,
        None,
        vec![object(
            &TYPES,
            1,
            ClassId::RESOURCE_MANAGER,
            resource_manager(),
        )],
        &["resources.assets"],
    );
    write_file(
        dir.path(),
        "resources.assets",
        &TYPES,
        None,
        quad_objects(rig),
        &["Library/unity default resources"],
    );
    let output = dir.path().join("out");
    let plan = plan_player_resources(dir.path(), &ScriptLayouts::new(Vec::new()), &output).unwrap();
    assert_eq!(plan.entries.len(), 1);
    let prefab = plan.entries[0].asset.unwrap();
    let ResourceAsset::Prefab { plan: file, .. } = &plan.assets[prefab] else {
        panic!("expected a planned prefab: {:?}", plan.assets[prefab]);
    };
    assert_eq!(plan.assets.len(), 2);
    assert_eq!(plan.differences, Vec::<String>::new());
    let shape = json!({"type": "PrimitiveMesh", "shape": "Quad"});
    let mesh = plan
        .assets
        .iter()
        .position(|asset| serde_json::to_value(asset).unwrap() == shape)
        .unwrap();
    let bytes = std::fs::read(output.join(file)).unwrap();
    let scene: Json = serde_json::from_slice(&bytes).unwrap();
    assert_quad_bindings(&scene, mesh, rig);
}

#[test]
fn empty_rig_shares_the_built_in_quad_without_reading_its_missing_file() {
    assert_quad_scene(&Rig::default());
}

#[test]
fn empty_rig_prefab_shares_the_built_in_quad_without_reading_its_missing_file() {
    assert_quad_prefab(&Rig::default());
}

#[test]
fn explicit_rig_keeps_its_bone_and_root_for_the_built_in_quad() {
    let rig = Rig {
        bones: &[ptr(0, 3)],
        root_bone: ptr(0, 3),
    };
    assert_quad_scene(&rig);
    assert_quad_prefab(&rig);
}
