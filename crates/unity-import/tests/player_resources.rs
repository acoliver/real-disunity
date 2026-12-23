#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};
use std::path::Path;

use serde_json::json;
use worldrunner_unity_import::{
    PlayerError,
    player_identity::{
        QualityLevels, player_identity, player_project_graphics, player_quality, player_scene_paths,
    },
    player_resources::{ResourceAsset, ResourcesPlan, plan_player_resources},
};
use worldrunner_unity_serialized::{
    ClassId,
    player_settings::{FIELDS, Field},
    script_data::{FieldType, Primitive, ScriptField, ScriptLayouts, ScriptType},
    write::ObjectWriter,
};

const TYPES: [ClassId; 8] = [
    ClassId::RESOURCE_MANAGER,
    ClassId::TEXT_ASSET,
    ClassId::MONO_BEHAVIOUR,
    ClassId::MONO_SCRIPT,
    ClassId::LIGHT,
    ClassId::BUILD_SETTINGS,
    ClassId::PLAYER_SETTINGS,
    ClassId::QUALITY_SETTINGS,
];

fn resource_manager() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    let entries = [
        ("text/hello", ptr(1, 2)),
        ("config/main", ptr(1, 3)),
        ("art/light", ptr(1, 4)),
        ("stripped", ptr(0, 0)),
    ];
    w.i32(4);
    for (path, target) in entries {
        w.string(path).unwrap().pptr(target);
    }
    w.i32(0);
    w.finish()
}

fn text_asset() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string("hello").unwrap().byte_array(b"hi there").unwrap();
    w.finish()
}

fn script() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string("Config").unwrap().i32(0).bytes(&[0; 16]);
    w.string("Config")
        .unwrap()
        .string("Example")
        .unwrap()
        .string("Example.Game.dll")
        .unwrap();
    w.finish()
}

fn pair_script() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string("Pair").unwrap().i32(0).bytes(&[0; 16]);
    w.string("Pair")
        .unwrap()
        .string("Example")
        .unwrap()
        .string("Example.Game.dll")
        .unwrap();
    w.finish()
}

/// A `Config` asset named `main` holding a level, the text asset and an unplanned light.
fn config() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 0))
        .u8(1)
        .align()
        .pptr(ptr(0, 5))
        .string("main")
        .unwrap()
        .i32(3)
        .pptr(ptr(0, 2))
        .pptr(ptr(0, 4));
    w.finish()
}

fn layouts() -> ScriptLayouts {
    let field = |name: &str, ty| ScriptField {
        name: name.to_owned(),
        ty,
    };
    let object = || FieldType::Object("UnityEngine.Object".to_owned());
    ScriptLayouts::new(vec![ScriptType {
        key: "Example.Game:Example.Config".to_owned(),
        value_type: false,
        fields: vec![
            field("level", FieldType::Primitive(Primitive::I32)),
            field("notes", object()),
            field("light", object()),
        ],
    }])
}

/// Plans the resources of a player with a text asset, a script asset and a light.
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
            resource_manager(),
        )],
        &["resources.assets"],
    );
    write_file(
        dir.path(),
        "resources.assets",
        &TYPES,
        Some([7; 16]),
        vec![
            object(&TYPES, 2, ClassId::TEXT_ASSET, text_asset()),
            object(&TYPES, 3, ClassId::MONO_BEHAVIOUR, config()),
            object(&TYPES, 4, ClassId::LIGHT, Vec::new()),
            object(&TYPES, 5, ClassId::MONO_SCRIPT, script()),
        ],
        &[],
    );
    let plan = plan_player_resources(dir.path(), &layouts(), &dir.path().join("out")).unwrap();
    (dir, plan)
}

#[test]
fn lists_every_named_resource_with_its_class() {
    let (_dir, plan) = planned();
    let entries: Vec<_> = plan
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e.class.as_str(), e.asset))
        .collect();
    assert_eq!(
        entries,
        [
            ("text/hello", "TextAsset", Some(0)),
            ("config/main", "MonoBehaviour", Some(1)),
            ("art/light", "Light", None),
        ]
    );
    assert_eq!(
        plan.differences,
        [
            "resource stripped names no object",
            "resource main.light: references object 4 of file 0, which the plan does not hold",
        ]
    );
}

fn resource_manager_ab() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(2);
    w.string("a").unwrap().pptr(ptr(1, 10));
    w.string("b").unwrap().pptr(ptr(1, 20));
    w.i32(0);
    w.finish()
}

fn layouts_ab() -> ScriptLayouts {
    let object = || FieldType::Object("UnityEngine.Object".to_owned());
    let field = |name: &str, ty| ScriptField {
        name: name.to_owned(),
        ty,
    };
    ScriptLayouts::new(vec![
        ScriptType {
            key: "Example.Game:Example.Config".to_owned(),
            value_type: false,
            fields: vec![
                field("level", FieldType::Primitive(Primitive::I32)),
                field("notes", object()),
                field("light", object()),
            ],
        },
        ScriptType {
            key: "Example.Game:Example.Pair".to_owned(),
            value_type: false,
            fields: vec![
                field("ref_b", object()),
                field("ref_c", object()),
                field("ref_light", object()),
            ],
        },
    ])
}

#[test]
fn admission_keeps_the_serial_order_indexes_and_differences() {
    // Asset A (path 10) references B (path 20) and C (path 30); B references C and D
    // (path 40). C is a script asset whose fields decode; D is a light, which the plan
    // does not hold. The serial walk admits B, then C (via A), then D's refusal via B,
    // in that order. The parallel planner must produce the same asset order, indexes,
    // sidecar names and differences order.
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
            resource_manager_ab(),
        )],
        &["resources.assets"],
    );
    // A: MonoBehaviour with Pair fields ref_b -> 20, ref_c -> 30, ref_light -> 40.
    let a = {
        let mut w = ObjectWriter::new(false);
        w.pptr(ptr(0, 0))
            .u8(1)
            .align()
            .pptr(ptr(0, 6))
            .string("a")
            .unwrap()
            .pptr(ptr(0, 20))
            .pptr(ptr(0, 30))
            .pptr(ptr(0, 40));
        w.finish()
    };
    // B: MonoBehaviour with Pair fields ref_b -> 30, ref_c -> 30, ref_light -> 40.
    let b = {
        let mut w = ObjectWriter::new(false);
        w.pptr(ptr(0, 0))
            .u8(1)
            .align()
            .pptr(ptr(0, 6))
            .string("b")
            .unwrap()
            .pptr(ptr(0, 30))
            .pptr(ptr(0, 30))
            .pptr(ptr(0, 40));
        w.finish()
    };
    // C: MonoBehaviour, a Config asset: level 9, notes null, light null.
    let c = {
        let mut w = ObjectWriter::new(false);
        w.pptr(ptr(0, 0))
            .u8(1)
            .align()
            .pptr(ptr(0, 5))
            .string("c")
            .unwrap()
            .i32(9)
            .pptr(ptr(0, 0))
            .pptr(ptr(0, 0));
        w.finish()
    };
    write_file(
        dir.path(),
        "resources.assets",
        &TYPES,
        Some([7; 16]),
        vec![
            object(&TYPES, 10, ClassId::MONO_BEHAVIOUR, a),
            object(&TYPES, 20, ClassId::MONO_BEHAVIOUR, b),
            object(&TYPES, 30, ClassId::MONO_BEHAVIOUR, c),
            object(&TYPES, 40, ClassId::LIGHT, Vec::new()),
            object(&TYPES, 5, ClassId::MONO_SCRIPT, script()),
            object(&TYPES, 6, ClassId::MONO_SCRIPT, pair_script()),
        ],
        &[],
    );
    let layouts = layouts_ab();
    let plan = plan_player_resources(dir.path(), &layouts, &dir.path().join("out")).unwrap();
    // Entries: a -> 0, b -> 1. The queue then admits C at index 2 via A's ref_c
    // (before B's own references are planned), and D is refused.
    assert_eq!(
        plan.entries
            .iter()
            .map(|e| (e.path.as_str(), e.asset))
            .collect::<Vec<_>>(),
        [("a", Some(0)), ("b", Some(1))]
    );
    assert_eq!(plan.assets.len(), 3);
    let read =
        |i: usize| std::fs::read(dir.path().join(format!("out/resources/{i}.json"))).unwrap();
    // A references B at index 1 and C at index 2; its light reference is null.
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&read(0)).unwrap(),
        json!({"ref_b": {"$asset": 1}, "ref_c": {"$asset": 2}, "ref_light": null})
    );
    // B references C at index 2 (admitted by A first) and its light is null.
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&read(1)).unwrap(),
        json!({"ref_b": {"$asset": 2}, "ref_c": {"$asset": 2}, "ref_light": null})
    );
    // C is a Config asset at index 2.
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&read(2)).unwrap(),
        json!({"level": "9", "notes": null, "light": null})
    );
    // Differences in discovery order: A's light, then B's light.
    assert_eq!(
        plan.differences,
        [
            "resource a.ref_light: references object 40 of file 0, which the plan does not hold",
            "resource b.ref_light: references object 40 of file 0, which the plan does not hold",
        ]
    );
}

#[test]
fn plans_text_by_its_bytes_and_scripts_by_their_fields() {
    let (dir, plan) = planned();
    let ResourceAsset::TextAsset {
        name,
        file,
        offset,
        length,
    } = &plan.assets[0]
    else {
        panic!("the first asset is the text: {:?}", plan.assets[0])
    };
    let bytes = std::fs::read(file).unwrap();
    let start = usize::try_from(*offset).unwrap();
    let end = start + usize::try_from(*length).unwrap();
    assert_eq!(
        (name.as_str(), &bytes[start..end]),
        ("hello", &b"hi there"[..])
    );
    let ResourceAsset::Script {
        class,
        assembly,
        name,
        fields,
    } = &plan.assets[1]
    else {
        panic!("the second asset is the script: {:?}", plan.assets[1])
    };
    assert_eq!(
        (class.as_str(), assembly.as_str(), name.as_str()),
        ("Example.Config", "Example.Game", "main")
    );
    let path = dir.path().join("out").join(fields);
    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(
        written,
        json!({"level": "3", "notes": {"$asset": 0}, "light": null})
    );
}

/// `PlayerSettings` bytes naming the company, product and version, with every other field
/// zero and every collection empty.
fn player_settings() -> Vec<u8> {
    player_settings_in(0)
}

/// [`player_settings`] with the stored `m_ActiveColorSpace` `space`.
fn player_settings_in(space: i32) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    for &(name, field, aligned) in FIELDS {
        match field {
            Field::I32 if name == "m_ActiveColorSpace" => {
                w.i32(space);
            }
            Field::Bool => {
                w.u8(0);
            }
            Field::I32
            | Field::U32
            | Field::F32
            | Field::SplashLogos
            | Field::StringIntMap
            | Field::I32s => {
                w.i32(0);
            }
            Field::Str => {
                let text = match name {
                    "companyName" => "Studio",
                    "productName" => "Demo",
                    "bundleVersion" => "2.0.1",
                    _ => "",
                };
                w.string(text).unwrap();
            }
            Field::PPtr => {
                w.pptr(ptr(0, 0));
            }
            Field::Floats(n) => {
                w.floats(&vec![0.0; n]);
            }
            Field::Bytes(n) => {
                w.bytes(&vec![0; n]);
            }
        }
        if aligned {
            w.align();
        }
    }
    w.i32(77);
    w.finish()
}

fn build_settings(version: &str) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    for _ in 0..4 {
        w.i32(0);
    }
    w.bytes(&[0; 14]).align();
    w.string(version).unwrap().string("").unwrap().i32(0);
    w.finish()
}

#[test]
fn reads_the_identity_a_player_reports() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("Demo_Data");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(dir.path().join("UnityPlayer.dll"), b"").unwrap();
    write_file(
        &data,
        "globalgamemanagers",
        &TYPES,
        Some([7; 16]),
        vec![
            object(
                &TYPES,
                1,
                ClassId::BUILD_SETTINGS,
                build_settings("6000.3.15f1"),
            ),
            object(&TYPES, 2, ClassId::PLAYER_SETTINGS, player_settings()),
        ],
        &[],
    );
    let identity = player_identity(&data).unwrap();
    assert_eq!(
        (
            identity.company_name.as_str(),
            identity.product_name.as_str(),
            identity.version.as_str(),
            identity.unity_version.as_str(),
            identity.platform,
        ),
        ("Studio", "Demo", "2.0.1", "6000.3.15f1", "WindowsPlayer")
    );
    // Another release's settings layout is not read; the names come from app.info.
    std::fs::remove_file(dir.path().join("UnityPlayer.dll")).unwrap();
    std::fs::write(data.join("app.info"), "Other Studio\nOther Demo").unwrap();
    write_file(
        &data,
        "globalgamemanagers",
        &TYPES,
        Some([7; 16]),
        vec![
            object(
                &TYPES,
                1,
                ClassId::BUILD_SETTINGS,
                build_settings("2022.3.1f1"),
            ),
            object(&TYPES, 2, ClassId::PLAYER_SETTINGS, vec![0; 4]),
        ],
        &[],
    );
    let identity = player_identity(&data).unwrap();
    assert_eq!(
        (
            identity.company_name.as_str(),
            identity.product_name.as_str(),
            identity.version.as_str(),
            identity.platform,
        ),
        ("Other Studio", "Other Demo", "", "LinuxPlayer")
    );
}

/// Writes a 6000.3 player's managers with the project color space `space` into `data`.
fn write_managers_in(data: &Path, release: &str, space: i32) {
    write_file(
        data,
        "globalgamemanagers",
        &TYPES,
        Some([7; 16]),
        vec![
            object(&TYPES, 1, ClassId::BUILD_SETTINGS, build_settings(release)),
            object(
                &TYPES,
                2,
                ClassId::PLAYER_SETTINGS,
                player_settings_in(space),
            ),
        ],
        &[],
    );
}

#[test]
fn the_plan_carries_the_project_color_space() {
    let dir = tempfile::tempdir().unwrap();
    for (stored, name) in [(0, "gamma"), (1, "linear")] {
        write_managers_in(dir.path(), "6000.3.15f1", stored);
        let graphics = player_project_graphics(dir.path()).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(graphics).unwrap(),
            json!({ "color_space": name })
        );
    }
}

#[test]
fn only_a_linear_project_says_it_is_linear() {
    let dir = tempfile::tempdir().unwrap();
    for (stored, linear) in [(0, false), (1, true)] {
        write_managers_in(dir.path(), "6000.3.15f1", stored);
        let graphics = player_project_graphics(dir.path()).unwrap().unwrap();
        assert_eq!(graphics.is_linear(), linear);
    }
}

#[test]
fn a_color_space_outside_gamma_and_linear_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    write_managers_in(dir.path(), "6000.3.15f1", 5);
    assert!(player_project_graphics(dir.path()).is_err());
}

#[test]
fn a_release_whose_settings_layout_is_unread_gives_no_color_space() {
    let dir = tempfile::tempdir().unwrap();
    write_managers_in(dir.path(), "2022.3.1f1", 1);
    assert_eq!(player_project_graphics(dir.path()).unwrap(), None);
    write_file(
        dir.path(),
        "globalgamemanagers",
        &TYPES,
        Some([7; 16]),
        Vec::new(),
        &[],
    );
    assert_eq!(player_project_graphics(dir.path()).unwrap(), None);
}

/// Writes a 6000.3 player's managers naming Studio's Demo into `data`.
fn write_managers(data: &Path) {
    write_file(
        data,
        "globalgamemanagers",
        &TYPES,
        Some([7; 16]),
        vec![
            object(
                &TYPES,
                1,
                ClassId::BUILD_SETTINGS,
                build_settings("6000.3.15f1"),
            ),
            object(&TYPES, 2, ClassId::PLAYER_SETTINGS, player_settings()),
        ],
        &[],
    );
}

#[test]
fn rejects_decoded_names_that_app_info_contradicts() {
    let dir = tempfile::tempdir().unwrap();
    write_managers(dir.path());
    std::fs::write(dir.path().join("app.info"), "Studio\nDemo").unwrap();
    assert_eq!(player_identity(dir.path()).unwrap().product_name, "Demo");
    std::fs::write(dir.path().join("app.info"), "Studio\nOther Demo").unwrap();
    match player_identity(dir.path()) {
        Err(PlayerError::IdentityMismatch {
            decoded, app_info, ..
        }) => {
            assert_eq!(decoded.1, "Demo");
            assert_eq!(app_info.1, "Other Demo");
        }
        other => panic!("a contradiction is reported: {other:?}"),
    }
}

#[test]
fn recognizes_a_macos_app_bundle() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("Demo.app/Contents/Resources/Data");
    std::fs::create_dir_all(&data).unwrap();
    write_managers(&data);
    assert_eq!(player_identity(&data).unwrap().platform, "OSXPlayer");
}

fn quality_settings(current: i32, names: &[&str]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(current).i32(i32::try_from(names.len()).unwrap());
    for name in names {
        w.string(name).unwrap().bytes(&[0x5A; 192]);
    }
    w.bytes(&[0; 8]);
    w.finish()
}

#[test]
fn reads_the_quality_levels_a_player_defines() {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "globalgamemanagers",
        &TYPES,
        Some([7; 16]),
        vec![
            object(
                &TYPES,
                1,
                ClassId::BUILD_SETTINGS,
                build_settings("6000.3.15f1"),
            ),
            object(
                &TYPES,
                2,
                ClassId::QUALITY_SETTINGS,
                quality_settings(1, &["Low", "Medium", "High"]),
            ),
        ],
        &[],
    );
    let quality = player_quality(dir.path()).unwrap().unwrap();
    assert_eq!(
        quality,
        QualityLevels {
            names: vec!["Low".into(), "Medium".into(), "High".into()],
            current: 1,
        }
    );
    // The play request carries the levels in this shape.
    assert_eq!(
        serde_json::to_value(&quality).unwrap(),
        json!({"names": ["Low", "Medium", "High"], "current": 1})
    );
}

#[test]
fn a_player_without_quality_settings_has_no_quality_levels() {
    let dir = tempfile::tempdir().unwrap();
    write_managers(dir.path());
    assert_eq!(player_quality(dir.path()).unwrap(), None);
}

fn build_settings_with_scenes(scenes: &[&str]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(i32::try_from(scenes.len()).unwrap());
    for scene in scenes {
        w.string(scene).unwrap();
    }
    for _ in 0..3 {
        w.i32(0);
    }
    w.bytes(&[0; 14]).align();
    w.string("6000.3.15f1").unwrap().string("").unwrap().i32(0);
    w.finish()
}

#[test]
fn reads_the_scene_paths_of_a_players_build_in_build_order() {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "globalgamemanagers",
        &TYPES,
        Some([7; 16]),
        vec![object(
            &TYPES,
            1,
            ClassId::BUILD_SETTINGS,
            build_settings_with_scenes(&[
                "Assets/GameAssets/Scenes/StartScreen.unity",
                "Assets/GameAssets/Scenes/MainGame.unity",
            ]),
        )],
        &[],
    );
    assert_eq!(
        player_scene_paths(dir.path()).unwrap(),
        vec![
            "Assets/GameAssets/Scenes/StartScreen.unity".to_owned(),
            "Assets/GameAssets/Scenes/MainGame.unity".to_owned(),
        ]
    );
}

#[test]
fn a_player_without_build_settings_lists_no_scenes() {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "globalgamemanagers",
        &TYPES,
        Some([7; 16]),
        vec![],
        &[],
    );
    assert!(player_scene_paths(dir.path()).unwrap().is_empty());
}
