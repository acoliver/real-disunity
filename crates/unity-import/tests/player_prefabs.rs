//! Resource game objects planned as prefabs: a scene plan of template objects per prefab.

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
    script_data::{FieldType, Primitive, ScriptField, ScriptLayouts, ScriptType},
    write::{ObjectData, ObjectWriter},
};

#[path = "support/sprite_bytes.rs"]
mod sprite_bytes;
#[path = "support/sprite_renderer_bytes.rs"]
mod sprite_renderer_bytes;
use sprite_bytes::{Pixels, sprite, texture};
use sprite_renderer_bytes::{material, sprite_renderer};

const TYPES: [ClassId; 10] = [
    ClassId::RESOURCE_MANAGER,
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::MONO_BEHAVIOUR,
    ClassId::MONO_SCRIPT,
    ClassId::TEXT_ASSET,
    ClassId::SPRITE_RENDERER,
    ClassId::SPRITE,
    ClassId::TEXTURE_2D,
    ClassId::MATERIAL,
];

/// Resource objects of `resources.assets` (path IDs in the player):
/// 10 Crate (root) with 11 transform, script 14 and child 12 Lid with transform 13;
/// 30 Broken, whose script has no layout; 40 Hidden, which the container does not list;
/// 50 a text asset; 20 a script asset `Config`; 16, 17 and 18 scripts.
const CONTAINER: [(&str, i64); 5] = [
    ("prefabs/crate", 10),
    ("prefabs/broken", 30),
    ("prefabs/lid", 12),
    ("text/notes", 50),
    ("config/main", 20),
];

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
        .u32(8)
        .string(name)
        .unwrap()
        .u16(0)
        .u8(1);
    w.finish()
}

fn transform(game_object: i64, father: PPtr, children: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, game_object)).floats(&[0.0, 0.0, 0.0, 1.0]);
    w.floats(&[1.0, 2.0, 3.0]).floats(&[1.0; 3]);
    w.pptrs(children).unwrap().pptr(father);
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

/// A script component of `owner` (0 for a script asset) with `script` and reference fields.
fn behaviour(owner: i64, script: i64, name: &str, targets: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, owner))
        .u8(1)
        .align()
        .pptr(ptr(0, script))
        .string(name)
        .unwrap();
    for &target in targets {
        w.pptr(target);
    }
    w.finish()
}

fn text_asset() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string("notes").unwrap().byte_array(b"notes").unwrap();
    w.finish()
}

fn layouts() -> ScriptLayouts {
    let object = |name: &str| ScriptField {
        name: name.to_owned(),
        ty: FieldType::Object("UnityEngine.Object".to_owned()),
    };
    let level = ScriptField {
        name: "level".to_owned(),
        ty: FieldType::Primitive(Primitive::I32),
    };
    ScriptLayouts::new(vec![
        ScriptType {
            key: "Example.Game:Example.Crate".to_owned(),
            value_type: false,
            fields: vec![
                level,
                object("lid"),
                object("notes"),
                object("other"),
                object("beyond"),
            ],
        },
        ScriptType {
            key: "Example.Game:Example.Config".to_owned(),
            value_type: false,
            fields: vec![object("hidden"), object("lid")],
        },
    ])
}

fn crate_objects(crate_behaviour: Vec<u8>) -> Vec<ObjectData> {
    vec![
        object(
            &TYPES,
            10,
            ClassId::GAME_OBJECT,
            game_object("Crate", &[ptr(0, 11), ptr(0, 14)]),
        ),
        object(
            &TYPES,
            11,
            ClassId::TRANSFORM,
            transform(10, ptr(0, 0), &[ptr(0, 13)]),
        ),
        object(
            &TYPES,
            12,
            ClassId::GAME_OBJECT,
            game_object("Lid", &[ptr(0, 13)]),
        ),
        object(
            &TYPES,
            13,
            ClassId::TRANSFORM,
            transform(12, ptr(0, 11), &[]),
        ),
        object(&TYPES, 14, ClassId::MONO_BEHAVIOUR, crate_behaviour),
        object(&TYPES, 16, ClassId::MONO_SCRIPT, script("Crate")),
        object(&TYPES, 17, ClassId::MONO_SCRIPT, script("Nope")),
        object(&TYPES, 18, ClassId::MONO_SCRIPT, script("Config")),
        object(
            &TYPES,
            20,
            ClassId::MONO_BEHAVIOUR,
            behaviour(0, 18, "main", &[ptr(0, 40), ptr(0, 12)]),
        ),
    ]
}

fn unrelated_objects() -> Vec<ObjectData> {
    vec![
        object(
            &TYPES,
            30,
            ClassId::GAME_OBJECT,
            game_object("Broken", &[ptr(0, 31), ptr(0, 32)]),
        ),
        object(
            &TYPES,
            31,
            ClassId::TRANSFORM,
            transform(30, ptr(0, 0), &[]),
        ),
        object(
            &TYPES,
            32,
            ClassId::MONO_BEHAVIOUR,
            behaviour(30, 17, "", &[]),
        ),
        object(
            &TYPES,
            40,
            ClassId::GAME_OBJECT,
            game_object("Hidden", &[ptr(0, 41)]),
        ),
        object(
            &TYPES,
            41,
            ClassId::TRANSFORM,
            transform(40, ptr(0, 0), &[]),
        ),
        object(&TYPES, 50, ClassId::TEXT_ASSET, text_asset()),
    ]
}

fn objects() -> Vec<ObjectData> {
    let crate_fields = [ptr(0, 12), ptr(0, 50), ptr(0, 40), ptr(1, 99)];
    let mut crate_behaviour = behaviour(10, 16, "", &[]);
    let mut level = ObjectWriter::new(false);
    level.i32(4);
    crate_behaviour.extend(level.finish());
    for target in crate_fields {
        let mut writer = ObjectWriter::new(false);
        writer.pptr(target);
        crate_behaviour.extend(writer.finish());
    }
    let mut objects = crate_objects(crate_behaviour);
    objects.extend(unrelated_objects());
    objects
}

fn planned() -> (tempfile::TempDir, ResourcesPlan) {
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
            resource_manager(&CONTAINER),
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

fn read_plan(dir: &tempfile::TempDir, relative: &str) -> Json {
    let bytes = std::fs::read(dir.path().join("out").join(relative)).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn a_resource_game_object_plans_as_a_prefab_with_its_own_plan_file() {
    let (dir, plan) = planned();
    let entries: Vec<_> = plan
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e.class.as_str(), e.asset))
        .collect();
    assert_eq!(
        entries,
        [
            ("prefabs/crate", "GameObject", Some(0)),
            ("prefabs/broken", "GameObject", Some(1)),
            ("prefabs/lid", "GameObject", Some(2)),
            ("text/notes", "TextAsset", Some(3)),
            ("config/main", "MonoBehaviour", Some(4)),
        ]
    );
    let ResourceAsset::Prefab { name, plan: file } = &plan.assets[0] else {
        panic!("the crate is a prefab: {:?}", plan.assets[0])
    };
    assert_eq!((name.as_str(), file.as_str()), ("Crate", "prefabs/0.json"));
    let scene = read_plan(&dir, file);
    let objects = scene["objects"].as_array().unwrap();
    let summary: Vec<_> = objects
        .iter()
        .map(|o| {
            (
                o["name"].as_str().unwrap(),
                o["template"].as_bool().unwrap(),
                o["parent"].clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [("Crate", true, Json::Null), ("Lid", true, json!(0))]
    );
    assert_eq!(objects[0]["layer"], 8);
    assert_eq!(objects[0]["tag"], "Untagged");
    assert_eq!(objects[0]["position"], json!([1.0, 2.0, 3.0]));
}

#[test]
fn prefab_references_stay_in_the_prefab_or_name_resource_assets() {
    let (dir, plan) = planned();
    let scene = read_plan(&dir, "prefabs/0.json");
    let component = &scene["objects"][0]["components"][0];
    assert_eq!(component["class"], "Example.Crate");
    assert_eq!(
        component["fields"],
        json!({
            "level": "4",
            "lid": {"$object": 1},
            "notes": {"$asset": 3},
            "other": {"$asset": 5},
            "beyond": null,
        })
    );
    assert!(
        plan.differences.contains(
            &"prefab Crate: Crate.Example.Crate.beyond: references object 99 of file 1, which the plan does not hold"
                .to_owned()
        ),
        "{:?}",
        plan.differences
    );
}

#[test]
fn a_script_field_naming_a_prefab_root_plans_that_prefab_and_a_child_binds_null() {
    let (dir, plan) = planned();
    let ResourceAsset::Prefab { name, plan: file } = &plan.assets[5] else {
        panic!("Hidden is planned on demand: {:?}", plan.assets[5])
    };
    assert_eq!(name, "Hidden");
    assert_eq!(read_plan(&dir, file)["objects"][0]["name"], "Hidden");
    let ResourceAsset::Script { fields, .. } = &plan.assets[4] else {
        panic!("the config is a script asset: {:?}", plan.assets[4])
    };
    assert_eq!(
        read_plan(&dir, fields),
        json!({"hidden": {"$asset": 5}, "lid": null})
    );
    assert!(
        plan.differences
            .iter()
            .any(|d| d.starts_with("resource main.lid:") && d.contains("not a prefab root")),
        "{:?}",
        plan.differences
    );
}

#[test]
fn a_prefab_that_does_not_plan_keeps_its_error_and_the_rest_still_plan() {
    let (_dir, plan) = planned();
    let ResourceAsset::UnplannedPrefab { name, error } = &plan.assets[1] else {
        panic!("Broken fails: {:?}", plan.assets[1])
    };
    assert_eq!(name, "Broken");
    assert!(error.contains("Example.Game:Example.Nope"), "{error}");
    let ResourceAsset::UnplannedPrefab { name, error } = &plan.assets[2] else {
        panic!("Lid is not a root: {:?}", plan.assets[2])
    };
    assert_eq!(name, "Lid");
    assert!(error.contains("not a prefab root"), "{error}");
    assert!(matches!(plan.assets[3], ResourceAsset::TextAsset { .. }));
    assert!(
        plan.differences
            .iter()
            .any(|d| d.starts_with("prefab Broken did not plan:")),
        "{:?}",
        plan.differences
    );
    assert!(
        plan.differences
            .contains(&"2 prefabs did not plan".to_owned()),
        "{:?}",
        plan.differences
    );
}

fn sprite_prefab_objects(components: Vec<ObjectData>) -> Vec<ObjectData> {
    let mut all = vec![
        object(
            &TYPES,
            10,
            ClassId::GAME_OBJECT,
            game_object("Crest", &[ptr(0, 11), ptr(0, 14)]),
        ),
        object(
            &TYPES,
            11,
            ClassId::TRANSFORM,
            transform(10, ptr(0, 0), &[ptr(0, 13)]),
        ),
        object(
            &TYPES,
            13,
            ClassId::TRANSFORM,
            transform(12, ptr(0, 11), &[]),
        ),
        object(
            &TYPES,
            14,
            ClassId::MONO_BEHAVIOUR,
            behaviour(10, 16, "", &[ptr(0, 15)]),
        ),
        object(&TYPES, 16, ClassId::MONO_SCRIPT, script("Crest")),
        object(&TYPES, 20, ClassId::SPRITE, sprite("crest", 21, false)),
        object(
            &TYPES,
            21,
            ClassId::TEXTURE_2D,
            texture("crest sheet", 1, 2, &Pixels::Streamed("pixels.resS", 0, 16)),
        ),
        object(&TYPES, 22, ClassId::MATERIAL, material()),
        object(
            &TYPES,
            23,
            ClassId::TEXTURE_2D,
            texture("unused", 1, 2, &Pixels::Inline(&[0; 16])),
        ),
    ];
    let mut slots = vec![ptr(0, 13)];
    slots.extend(components.iter().map(|c| ptr(0, c.path_id)));
    all.push(object(
        &TYPES,
        12,
        ClassId::GAME_OBJECT,
        game_object("Leaf", &slots),
    ));
    all.extend(components);
    all
}

fn sprite_prefab(components: Vec<ObjectData>) -> (Json, Json) {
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
            resource_manager(&[("prefabs/crest", 10)]),
        )],
        &["resources.assets"],
    );
    let all = sprite_prefab_objects(components);
    write_file(
        dir.path(),
        "resources.assets",
        &TYPES,
        Some([7; 16]),
        all,
        &[],
    );
    std::fs::write(dir.path().join("pixels.resS"), [0_u8; 16]).unwrap();
    let layouts = ScriptLayouts::new(vec![ScriptType {
        key: "Example.Game:Example.Crest".into(),
        value_type: false,
        fields: vec![ScriptField {
            name: "leaf".into(),
            ty: FieldType::Object("UnityEngine.SpriteRenderer".into()),
        }],
    }]);
    let plan = plan_player_resources(dir.path(), &layouts, &dir.path().join("out")).unwrap();
    (
        read_plan(&dir, "prefabs/0.json"),
        serde_json::to_value(plan).unwrap(),
    )
}

#[test]
fn prefab_sprite_renderer_plans_its_resources_and_keeps_its_component_slot() {
    let (scene, resources) = sprite_prefab(vec![object(
        &TYPES,
        15,
        ClassId::SPRITE_RENDERER,
        sprite_renderer(12, ptr(0, 20), &[ptr(0, 22)], 0),
    )]);
    let leaf = &scene["objects"][1];
    let renderer = &leaf["components"][0];
    let assets = resources["assets"].as_array().unwrap();
    assert_eq!(
        renderer["type"],
        "SpriteRenderer",
        "class 212 planned as {renderer}; planned resource names: {:?}; differences: {}",
        assets.iter().map(|a| &a["name"]).collect::<Vec<_>>(),
        resources["differences"]
    );
    assert_eq!(leaf["parent"], 0);
    assert_eq!(
        scene["objects"][0]["components"][0]["fields"]["leaf"],
        json!({"$component": [1, 0]})
    );
    assert_eq!(scene["sprites"], json!([]));
    assert_eq!(scene["assets"], json!([]));
    let asset = |i: &Json| &assets[usize::try_from(i.as_u64().unwrap()).unwrap()];
    let sprite = asset(&renderer["sprite_asset"]);
    assert_eq!(sprite["type"], "Sprite");
    assert_eq!(sprite["name"], "crest");
    assert_eq!(asset(&sprite["texture"]["$asset"])["name"], "crest sheet");
    assert_eq!(asset(&renderer["material"])["name"], "Crest Ink");
    assert_eq!(renderer["enabled"], false);
    assert_eq!(renderer["color"], json!([0.25, 0.5, 0.75, 1.0]));
    assert_eq!(
        (&renderer["flip_x"], &renderer["flip_y"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(renderer["sorting_layer_id"], -123);
    assert_eq!(renderer["sorting_order"], 7);
    assert_eq!(renderer["rendering_layer_mask"], 0xF0F0);
    assert!(renderer["sprite"].is_null());
}

#[test]
fn null_sprite_and_empty_or_null_material_slot_keep_a_renderer() {
    let null = ptr(0, 0);
    let (scene, resources) = sprite_prefab(vec![
        object(
            &TYPES,
            15,
            ClassId::SPRITE_RENDERER,
            sprite_renderer(12, null, &[], 0),
        ),
        object(
            &TYPES,
            17,
            ClassId::SPRITE_RENDERER,
            sprite_renderer(12, null, &[null], 0),
        ),
    ]);
    for renderer in scene["objects"][1]["components"].as_array().unwrap() {
        assert_eq!(renderer["type"], "SpriteRenderer", "{renderer}");
        assert!(renderer["sprite_asset"].is_null());
        assert_eq!(renderer["material"], "SpritesDefault");
    }
    assert_eq!(resources["assets"].as_array().unwrap().len(), 1);
    assert_eq!(resources["differences"], json!([]));
}

#[test]
fn unsupported_sprite_renderers_name_the_problem_and_keep_their_slots() {
    let sprite = ptr(0, 20);
    let null = ptr(0, 0);
    let mut truncated = sprite_renderer(12, sprite, &[], 0);
    truncated.pop();
    let (scene, resources) = sprite_prefab(vec![
        object(
            &TYPES,
            15,
            ClassId::SPRITE_RENDERER,
            sprite_renderer(12, sprite, &[], 1),
        ),
        object(
            &TYPES,
            17,
            ClassId::SPRITE_RENDERER,
            sprite_renderer(12, sprite, &[ptr(0, 999)], 0),
        ),
        object(
            &TYPES,
            18,
            ClassId::SPRITE_RENDERER,
            sprite_renderer(12, ptr(0, 998), &[], 0),
        ),
        object(
            &TYPES,
            19,
            ClassId::SPRITE_RENDERER,
            sprite_renderer(12, sprite, &[null, ptr(0, 22)], 0),
        ),
        object(&TYPES, 24, ClassId::SPRITE_RENDERER, truncated),
    ]);
    let components = scene["objects"][1]["components"].as_array().unwrap();
    assert_eq!(components.len(), 5);
    for renderer in components {
        assert_eq!(
            *renderer,
            json!({"type": "Unsupported", "class": "SpriteRenderer"})
        );
    }
    let differences = resources["differences"].as_array().unwrap();
    for reason in [
        "draw mode 1",
        "material slot 0",
        "sprite references object 998",
        "2 material slots",
        "truncated",
    ] {
        assert!(
            differences.iter().any(|d| {
                let text = d.as_str().unwrap();
                text.contains("Leaf: SpriteRenderer") && text.contains(reason)
            }),
            "missing {reason}: {differences:?}"
        );
    }
}
