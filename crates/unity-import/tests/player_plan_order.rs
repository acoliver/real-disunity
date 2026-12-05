//! A script component of a player scene always carries the execution order its script stores,
//! 0 included, because a player's order replaces the class's attribute.

use std::path::Path;

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};
use worldrunner_unity_import::{plan::PlanComponent, player_plan::plan_player_scene};
use worldrunner_unity_serialized::{
    ClassId,
    script_data::{ScriptLayouts, ScriptType},
    write::ObjectWriter,
};

const TYPES: [ClassId; 4] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::MONO_BEHAVIOUR,
    ClassId::MONO_SCRIPT,
];

fn game_object() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptrs(&[ptr(0, 3), ptr(0, 4)])
        .unwrap()
        .u32(0)
        .string("Setup")
        .unwrap()
        .u16(0)
        .u8(1);
    w.finish()
}

fn transform() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 2)).floats(&[0.0, 0.0, 0.0, 1.0]);
    w.floats(&[0.0; 3]).floats(&[1.0; 3]);
    w.pptrs(&[]).unwrap().pptr(ptr(0, 0));
    w.finish()
}

fn behaviour() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 2))
        .u8(1)
        .align()
        .pptr(ptr(0, 5))
        .string("")
        .unwrap();
    w.finish()
}

/// The script `Setup` of `Example.Game`, with the execution order a player stores for it.
fn script(execution_order: i32) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string("Setup")
        .unwrap()
        .i32(execution_order)
        .bytes(&[0; 16]);
    w.string("Setup")
        .unwrap()
        .string("Example")
        .unwrap()
        .string("Example.Game.dll")
        .unwrap();
    w.finish()
}

fn write_scene(dir: &Path, execution_order: i32) {
    write_file(
        dir,
        "level0",
        &TYPES,
        Some([7; 16]),
        vec![
            object(&TYPES, 2, ClassId::GAME_OBJECT, game_object()),
            object(&TYPES, 3, ClassId::TRANSFORM, transform()),
            object(&TYPES, 4, ClassId::MONO_BEHAVIOUR, behaviour()),
            object(&TYPES, 5, ClassId::MONO_SCRIPT, script(execution_order)),
        ],
        &[],
    );
}

fn plan_with_order(execution_order: i32) -> serde_json::Value {
    let dir = tempfile::tempdir().unwrap();
    write_scene(dir.path(), execution_order);
    let layouts = ScriptLayouts::new(vec![ScriptType {
        key: "Example.Game:Example.Setup".to_owned(),
        value_type: false,
        fields: Vec::new(),
    }]);
    let plan = plan_player_scene(dir.path(), "level0", &layouts).unwrap();
    assert!(matches!(
        plan.objects[0].components[..],
        [PlanComponent::Script { .. }]
    ));
    serde_json::to_value(&plan.objects[0].components[0]).unwrap()
}

#[test]
fn a_script_component_carries_the_order_its_script_stores() {
    let component = plan_with_order(-200);
    assert_eq!(component["execution_order"], -200);
}

#[test]
fn an_order_of_zero_is_carried_so_it_replaces_a_class_attribute() {
    let component = plan_with_order(0);
    assert_eq!(component["execution_order"], 0, "{component}");
}
