//! A font a resource names is planned with the byte range of its font file, so the engine can load
//! a face from it.
#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};

use worldrunner_unity_import::player_resources::{ResourceAsset, plan_player_resources};
use worldrunner_unity_serialized::{ClassId, script_data::ScriptLayouts, write::ObjectWriter};

#[path = "support/font_bytes.rs"]
mod font_bytes;
use font_bytes::font;

const TYPES: [ClassId; 2] = [ClassId::RESOURCE_MANAGER, ClassId::FONT];
const FONT_FILE: &[u8] = b"\x00\x01\x00\x00 not a real font, only bytes to find again";

fn resource_manager() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(2);
    for (path, target) in [("fonts/sans", ptr(1, 2)), ("fonts/empty", ptr(1, 3))] {
        w.string(path).unwrap().pptr(target);
    }
    w.i32(0);
    w.finish()
}

#[test]
fn a_resource_font_is_planned_with_the_range_of_its_file() {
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
        vec![
            object(&TYPES, 2, ClassId::FONT, font("Sans", FONT_FILE)),
            object(&TYPES, 3, ClassId::FONT, font("Empty", &[])),
        ],
        &[],
    );
    let plan = plan_player_resources(
        dir.path(),
        &ScriptLayouts::new(Vec::new()),
        &dir.path().join("out"),
    )
    .unwrap();
    let entries: Vec<_> = plan
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e.class.as_str(), e.asset))
        .collect();
    assert_eq!(
        entries,
        [
            ("fonts/sans", "Font", Some(0)),
            ("fonts/empty", "Font", Some(1))
        ]
    );
    let ResourceAsset::Font {
        name,
        file,
        offset,
        length,
    } = &plan.assets[0]
    else {
        panic!("the first asset is a font: {:?}", plan.assets[0])
    };
    let bytes = std::fs::read(file).unwrap();
    let start = usize::try_from(*offset).unwrap();
    let end = start + usize::try_from(*length).unwrap();
    assert_eq!((name.as_str(), &bytes[start..end]), ("Sans", FONT_FILE));
    let ResourceAsset::Font { name, length, .. } = &plan.assets[1] else {
        panic!("the second asset is a font: {:?}", plan.assets[1])
    };
    assert_eq!((name.as_str(), *length), ("Empty", 0));
}
