//! Texture arrays that the script fields of a player's resources name.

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
    write::ObjectWriter,
};

const TYPES: [ClassId; 5] = [
    ClassId::RESOURCE_MANAGER,
    ClassId::TEXTURE_2D_ARRAY,
    ClassId::MONO_BEHAVIOUR,
    ClassId::MONO_SCRIPT,
    ClassId::TEXTURE_2D,
];

/// The streamed array's pixels: bytes 4 to 12 of `resources.assets.resS`.
const STREAM: [u8; 16] = [0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0];

/// An array of three 4x2 slices with two mips, trilinear, wrap modes 0, 1 and 2, whose pixels
/// are `pixels` when inline and the first eight bytes of `STREAM[4..]` when streamed.
fn array(name: &str, pixels: Option<&[u8]>) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string(name).unwrap().align();
    w.i32(1).u8(1).u8(0).align();
    w.i32(96).i32(4).i32(2).i32(3).i32(2).i32(0).u32(36);
    w.i32(2).i32(8).f32(0.5).i32(0).i32(1).i32(2);
    w.i32(0).u8(1).u8(0).u8(0).align();
    w.string("").unwrap().align();
    if let Some(pixels) = pixels {
        w.byte_array(pixels).unwrap();
        w.u64(0).u32(0).string("").unwrap().align();
    } else {
        w.byte_array(&[]).unwrap();
        w.u64(4)
            .u32(8)
            .string("archive:/CAB-1/resources.assets.resS")
            .unwrap();
        w.align();
    }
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

fn behaviour(targets: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 0)).u8(1).align().pptr(ptr(0, 5));
    w.string("main").unwrap();
    for &target in targets {
        w.pptr(target);
    }
    w.finish()
}

fn layouts() -> ScriptLayouts {
    ScriptLayouts::new(vec![ScriptType {
        key: "Example.Game:Example.Config".to_owned(),
        value_type: false,
        fields: ["albedo", "alpha", "again", "missing"]
            .iter()
            .map(|name| ScriptField {
                name: (*name).to_owned(),
                ty: FieldType::Object("UnityEngine.Texture2DArray".to_owned()),
            })
            .collect(),
    }])
}

fn resource_manager() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(1);
    w.string("config/main").unwrap().pptr(PPtr {
        file_id: 1,
        path_id: 6,
    });
    w.i32(0);
    w.finish()
}

/// A script asset whose fields name an inline array, a streamed one, the inline one again and
/// an object the file does not hold.
fn plan() -> (tempfile::TempDir, ResourcesPlan) {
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
    std::fs::write(dir.path().join("resources.assets.resS"), STREAM).unwrap();
    write_file(
        dir.path(),
        "resources.assets",
        &TYPES,
        Some([7; 16]),
        vec![
            object(
                &TYPES,
                2,
                ClassId::TEXTURE_2D_ARRAY,
                array("Albedo", Some(&[9, 8, 7])),
            ),
            object(&TYPES, 3, ClassId::TEXTURE_2D_ARRAY, array("Alpha", None)),
            object(&TYPES, 5, ClassId::MONO_SCRIPT, script()),
            object(
                &TYPES,
                6,
                ClassId::MONO_BEHAVIOUR,
                behaviour(&[ptr(0, 2), ptr(0, 3), ptr(0, 2), ptr(0, 99)]),
            ),
        ],
        &[],
    );
    let plan = plan_player_resources(dir.path(), &layouts(), &dir.path().join("out")).unwrap();
    (dir, plan)
}

fn as_json(plan: &ResourcesPlan, index: usize) -> Json {
    serde_json::to_value(&plan.assets[index]).unwrap()
}

fn fields(dir: &tempfile::TempDir, plan: &ResourcesPlan) -> Json {
    let file = plan
        .assets
        .iter()
        .find_map(|asset| match asset {
            ResourceAsset::Script { fields, .. } => Some(fields),
            _ => None,
        })
        .expect("the script asset");
    serde_json::from_slice(&std::fs::read(dir.path().join("out").join(file)).unwrap()).unwrap()
}

fn index_of(written: &Json, field: &str) -> usize {
    usize::try_from(written[field]["$asset"].as_u64().unwrap()).unwrap()
}

#[test]
fn an_inline_array_keeps_its_description_and_writes_its_bytes() {
    let (dir, plan) = plan();
    let index = index_of(&fields(&dir, &plan), "albedo");
    let asset = as_json(&plan, index);
    assert_eq!(
        asset["data"],
        json!({"file": format!("resources/{index}.bin"), "offset": 0, "size": 3})
    );
    let mut expected = json!({
        "type": "Texture2DArray", "name": "Albedo", "width": 4, "height": 2, "depth": 3,
        "graphics_format": 96, "mip_count": 2, "readable": true, "color_space": 1,
        "filter_mode": 2, "aniso_level": 8, "mip_bias": 0.5,
        "wrap_u": 0, "wrap_v": 1, "wrap_w": 2,
    });
    expected["data"] = asset["data"].clone();
    assert_eq!(asset, expected);
    let written = std::fs::read(
        dir.path()
            .join("out")
            .join(format!("resources/{index}.bin")),
    );
    assert_eq!(written.unwrap(), [9, 8, 7]);
}

#[test]
fn a_streamed_array_names_its_range_of_the_resource_file() {
    let (dir, plan) = plan();
    let asset = as_json(&plan, index_of(&fields(&dir, &plan), "alpha"));
    assert_eq!(asset["name"], "Alpha");
    assert_eq!(asset["width"], 4);
    assert_eq!(asset["height"], 2);
    assert_eq!(asset["depth"], 3);
    assert_eq!(asset["graphics_format"], 96);
    assert_eq!(asset["mip_count"], 2);
    assert_eq!(asset["readable"], true);
    assert_eq!(asset["color_space"], 1);
    assert_eq!(asset["filter_mode"], 2);
    assert_eq!(asset["aniso_level"], 8);
    assert_eq!(asset["mip_bias"], 0.5);
    assert_eq!(asset["wrap_u"], 0);
    assert_eq!(asset["wrap_v"], 1);
    assert_eq!(asset["wrap_w"], 2);
    assert_eq!(asset["data"]["offset"], 4);
    assert_eq!(asset["data"]["size"], 8);
    let file = asset["data"]["file"].as_str().unwrap();
    assert!(file.ends_with("resources.assets.resS"), "{file}");
    assert!(std::path::Path::new(file).is_absolute(), "{file}");
}

#[test]
fn two_references_to_one_array_share_one_asset() {
    let (dir, plan) = plan();
    let written = fields(&dir, &plan);
    assert_eq!(index_of(&written, "albedo"), index_of(&written, "again"));
    assert_ne!(index_of(&written, "albedo"), index_of(&written, "alpha"));
    let count = (0..plan.assets.len())
        .filter(|&i| as_json(&plan, i)["type"] == "Texture2DArray")
        .count();
    assert_eq!(count, 2);
}

#[test]
fn a_reference_to_an_object_the_file_lacks_binds_null_and_says_why() {
    let (dir, plan) = plan();
    assert_eq!(fields(&dir, &plan)["missing"], Json::Null);
    assert!(
        plan.differences
            .iter()
            .any(|line| line
                .contains("references object 99 of file 0, which the plan does not hold")),
        "{:?}",
        plan.differences
    );
}
