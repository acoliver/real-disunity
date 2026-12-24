#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};
use std::path::Path;

use serde_json::json;
use worldrunner_unity_import::{
    CanvasGroupInput, plan::PlanComponent, player_plan::plan_player_scene,
};
use worldrunner_unity_serialized::{
    ClassId, object::PPtr, script_data::ScriptLayouts, write::ObjectWriter,
};

const TYPES: [ClassId; 11] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::MONO_BEHAVIOUR,
    ClassId::MONO_SCRIPT,
    ClassId::LIGHT,
    ClassId::TAG_MANAGER,
    ClassId::CAMERA,
    ClassId::AUDIO_LISTENER,
    ClassId::CANVAS_GROUP,
    ClassId::CANVAS_RENDERER,
    ClassId::RENDER_TEXTURE,
];

fn game_object(name: &str, tag: u16, components: &[PPtr]) -> Vec<u8> {
    let mut writer = ObjectWriter::new(false);
    writer
        .pptrs(components)
        .unwrap()
        .u32(8)
        .string(name)
        .unwrap()
        .u16(tag)
        .u8(1);
    writer.finish()
}

fn transform(owner: i64, father: PPtr, children: &[PPtr]) -> Vec<u8> {
    let mut writer = ObjectWriter::new(false);
    writer.pptr(ptr(0, owner)).floats(&[0.0, 0.0, 0.0, 1.0]);
    writer.floats(&[1.0, 2.0, 3.0]).floats(&[1.0; 3]);
    writer.pptrs(children).unwrap().pptr(father);
    writer.finish()
}

fn light_bytes() -> Vec<u8> {
    let mut writer = ObjectWriter::new(false);
    writer
        .pptr(ptr(0, 0))
        .u8(1)
        .align()
        .i32(0)
        .floats(&[1.0, 0.5, 0.25, 1.0]);
    writer.floats(&[2.0, 12.0, 30.0, 20.0]).floats(&[4.0, 4.0]);
    writer
        .i32(0)
        .i32(-1)
        .i32(512)
        .floats(&[0.75, 0.0625, 0.5, 0.25]);
    writer.floats(&[0.0; 16]).u8(0).align();
    writer.pptr(ptr(0, 0)).u8(0).align();
    writer.i32(-1).i32(0).i32(2).i32(0).u8(0).align();
    writer.pptr(ptr(0, 0)).i32(0).u32(0xff).u32(3).i32(2).i32(0);
    writer
        .floats(&[1.0, 1.0])
        .f32(1.5)
        .f32(5_000.0)
        .u8(1)
        .align();
    writer.floats(&[0.0; 4]).bytes(&[0, 0, 0]).align();
    writer.i32(0).f32(1.0).u8(0).align();
    writer.finish()
}

/// A canvas group with the given alpha and flags.
fn group_bytes(enabled: bool, alpha: f32, flags: [bool; 3]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 2)).u8(u8::from(enabled)).align().f32(alpha);
    w.bytes(&flags.map(u8::from)).align();
    w.finish()
}

fn plan_group(bytes: Vec<u8>, other: Vec<u8>) -> Vec<PlanComponent> {
    plan_pair(ClassId::CANVAS_GROUP, bytes, other)
}

/// A panel holding a component of the given class and a light.
fn plan_pair(class_id: ClassId, bytes: Vec<u8>, other: Vec<u8>) -> Vec<PlanComponent> {
    let dir = tempfile::tempdir().unwrap();
    let panel = game_object("Panel", 5, &[ptr(0, 3), ptr(0, 4), ptr(0, 5)]);
    let objects = vec![
        object(&TYPES, 2, ClassId::GAME_OBJECT, panel),
        object(&TYPES, 3, ClassId::TRANSFORM, transform(2, ptr(0, 0), &[])),
        object(&TYPES, 4, class_id, bytes),
        object(&TYPES, 5, ClassId::LIGHT, other),
    ];
    write_file(dir.path(), "level0", &TYPES, Some([7; 16]), objects, &[]);
    let layouts = ScriptLayouts::new(Vec::new());
    let mut plan = plan_player_scene(dir.path(), "level0", &layouts).unwrap();
    assert_eq!(plan.differences, Vec::<String>::new());
    plan.objects.remove(0).components
}

#[test]
fn plans_a_canvas_group_with_its_decoded_values() {
    let light = light_bytes();
    for (enabled, alpha, flags) in [
        (false, 0.25, [false, true, true]),
        (true, 0.75, [true, false, true]),
        (true, 1.0, [true, true, false]),
    ] {
        let components = plan_group(group_bytes(enabled, alpha, flags), light.clone());
        let [
            PlanComponent::CanvasGroup {
                enabled: planned,
                alpha: planned_alpha,
                input,
            },
            PlanComponent::Light { .. },
        ] = &components[..]
        else {
            panic!("the panel has a group and a light: {components:?}")
        };
        assert_eq!((*planned, *planned_alpha), (enabled, f64::from(alpha)));
        let [interactable, blocks_raycasts, ignore_parent_groups] = flags;
        let expected = CanvasGroupInput {
            interactable,
            blocks_raycasts,
            ignore_parent_groups,
        };
        assert_eq!(*input, expected, "flags {flags:?}");
    }
}

#[test]
fn a_planned_canvas_group_serializes_flat() {
    let light = light_bytes();
    let components = plan_group(group_bytes(false, 0.5, [true, false, true]), light);
    assert_eq!(
        serde_json::to_value(&components[0]).unwrap(),
        json!({
            "type": "CanvasGroup", "enabled": false, "alpha": 0.5,
            "interactable": true, "blocks_raycasts": false, "ignore_parent_groups": true
        })
    );
}

/// A canvas renderer on object 2.
fn renderer_bytes(cull_transparent_mesh: bool) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 2)).u8(u8::from(cull_transparent_mesh));
    w.finish()
}

#[test]
fn plans_a_canvas_renderer_with_its_cull_setting() {
    let light = light_bytes();
    for cull in [false, true] {
        let components = plan_pair(
            ClassId::CANVAS_RENDERER,
            renderer_bytes(cull),
            light.clone(),
        );
        let [
            PlanComponent::CanvasRenderer {
                cull_transparent_mesh,
            },
            PlanComponent::Light { .. },
        ] = &components[..]
        else {
            panic!("the panel has a renderer and a light: {components:?}")
        };
        assert_eq!(*cull_transparent_mesh, cull);
    }
}

#[test]
fn a_planned_canvas_renderer_serializes_flat() {
    let light = light_bytes();
    let components = plan_pair(ClassId::CANVAS_RENDERER, renderer_bytes(true), light);
    assert_eq!(
        serde_json::to_value(&components[0]).unwrap(),
        json!({"type": "CanvasRenderer", "cull_transparent_mesh": true})
    );
}
