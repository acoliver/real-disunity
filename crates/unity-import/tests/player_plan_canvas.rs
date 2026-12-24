#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};
#[path = "support/plan_objects.rs"]
mod plan_objects;
use plan_objects::{TYPES, game_object, light_bytes, transform};
use std::path::Path;

use serde_json::json;
use worldrunner_unity_import::{
    CanvasGroupInput, plan::PlanComponent, player_plan::plan_player_scene,
};
use worldrunner_unity_serialized::{ClassId, script_data::ScriptLayouts, write::ObjectWriter};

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
    let light = light_bytes(0, 0, ptr(0, 0), ptr(0, 0));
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
    let light = light_bytes(0, 0, ptr(0, 0), ptr(0, 0));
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
    let light = light_bytes(0, 0, ptr(0, 0), ptr(0, 0));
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
    let light = light_bytes(0, 0, ptr(0, 0), ptr(0, 0));
    let components = plan_pair(ClassId::CANVAS_RENDERER, renderer_bytes(true), light);
    assert_eq!(
        serde_json::to_value(&components[0]).unwrap(),
        json!({"type": "CanvasRenderer", "cull_transparent_mesh": true})
    );
}
