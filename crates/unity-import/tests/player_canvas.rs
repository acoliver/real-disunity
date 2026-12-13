//! A player scene's canvases as plan components.
use std::path::Path;

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};
use serde_json::json;
use worldrunner_unity_import::{plan::PlanComponent, player_plan::plan_player_scene};
use worldrunner_unity_serialized::{
    ClassId,
    object::PPtr,
    script_data::{FieldType, ScriptField, ScriptLayouts, ScriptType},
    write::{ObjectData, ObjectWriter},
};

const TYPES: [ClassId; 6] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::CANVAS,
    ClassId::CAMERA,
    ClassId::MONO_BEHAVIOUR,
    ClassId::MONO_SCRIPT,
];

fn game_object(name: &str, components: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptrs(components).unwrap().u32(8).string(name).unwrap();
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

/// What a serialized canvas holds that the plan carries.
struct CanvasFields {
    render_mode: i32,
    camera: PPtr,
    plane_distance: f32,
    pixel_perfect: bool,
    sorting_layer_id: i32,
    sorting_order: i16,
    override_sorting: bool,
    target_display: u8,
}

fn canvas_bytes(canvas: &CanvasFields) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 2)).u8(1).align().i32(canvas.render_mode);
    w.pptr(canvas.camera).f32(canvas.plane_distance);
    w.bytes(&[
        u8::from(canvas.pixel_perfect),
        1,
        u8::from(canvas.override_sorting),
        0,
    ]);
    w.f32(0.0).u8(0).align().i32(0).i32(0);
    w.i32(canvas.sorting_layer_id).i16(canvas.sorting_order);
    w.u8(canvas.target_display);
    w.finish()
}

fn camera_bytes() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 0)).u8(1).align().u32(1);
    w.floats(&[0.25, 0.5, 0.75, 1.0]).i32(1);
    w.i32(2).i32(200).floats(&[0.005, 16.0, 10.0, 50.0]).i32(5);
    w.floats(&[2.0, 11.0, 0.25, 0.5, 36.0, 24.0, 0.1, -0.1]);
    w.floats(&[0.125, 0.25, 0.5, 0.75]);
    w.floats(&[0.5, 500.0, 50.0]).u8(0).align().f32(5.0);
    w.f32(2.0)
        .u32(0xffff_fffb)
        .i32(-1)
        .pptr(ptr(0, 0))
        .i32(1)
        .i32(2);
    w.bytes(&[1, 0, 1, 0, 1]).align().f32(0.022).f32(0.064);
    w.finish()
}

fn plan_canvases(canvas: &CanvasFields, with_camera: bool) -> Vec<PlanComponent> {
    let dir = tempfile::tempdir().unwrap();
    let (components, extra) = if with_camera {
        (vec![ptr(0, 3), ptr(0, 4), ptr(0, 5)], vec![camera_object()])
    } else {
        (vec![ptr(0, 3), ptr(0, 4)], Vec::new())
    };
    write_scene(dir.path(), canvas, &components, extra);
    let layouts = ScriptLayouts::new(Vec::new());
    let mut plan = plan_player_scene(dir.path(), "level0", &layouts).unwrap();
    plan.objects.remove(0).components
}

fn camera_object() -> ObjectData {
    object(&TYPES, 5, ClassId::CAMERA, camera_bytes())
}

/// A scene of one object holding the listed components, the canvas among them, and `extra` objects.
fn write_scene(dir: &Path, canvas: &CanvasFields, components: &[PPtr], extra: Vec<ObjectData>) {
    let mut objects = vec![
        object(
            &TYPES,
            2,
            ClassId::GAME_OBJECT,
            game_object("Canvas", components),
        ),
        object(&TYPES, 3, ClassId::TRANSFORM, transform(2)),
        object(&TYPES, 4, ClassId::CANVAS, canvas_bytes(canvas)),
    ];
    objects.extend(extra);
    write_file(dir, "level0", &TYPES, Some([7; 16]), objects, &[]);
}

fn overlay() -> CanvasFields {
    CanvasFields {
        render_mode: 0,
        camera: ptr(0, 0),
        plane_distance: 100.0,
        pixel_perfect: false,
        sorting_layer_id: 0,
        sorting_order: 0,
        override_sorting: false,
        target_display: 0,
    }
}

#[test]
fn plans_a_canvas_with_its_mode_sorting_and_pixel_settings() {
    let canvas = CanvasFields {
        render_mode: 2,
        plane_distance: 12.5,
        pixel_perfect: true,
        sorting_layer_id: 934_472_021,
        sorting_order: -7,
        target_display: 1,
        ..overlay()
    };
    let components = plan_canvases(&canvas, false);
    assert_eq!(
        serde_json::to_value(&components).unwrap(),
        json!([{
            "type": "Canvas", "render_mode": "WorldSpace", "camera": null,
            "plane_distance": 12.5, "pixel_perfect": true,
            "sorting_layer_id": 934_472_021, "sorting_order": -7,
            "override_sorting": false, "target_display": 1
        }])
    );
}

#[test]
fn a_nested_canvas_keeps_the_override_sorting_its_scene_authored() {
    let canvas = CanvasFields {
        sorting_order: 32_761,
        override_sorting: true,
        ..overlay()
    };
    let components = plan_canvases(&canvas, false);
    let [
        PlanComponent::Canvas {
            override_sorting, ..
        },
        ..,
    ] = &components[..]
    else {
        panic!("the object has a canvas: {components:?}")
    };
    assert!(
        *override_sorting,
        "the authored override sorting is planned"
    );
    let value = serde_json::to_value(&components).unwrap();
    assert_eq!(value[0]["override_sorting"], json!(true));
    assert_eq!(value[0]["sorting_order"], json!(32_761));
    let without = plan_canvases(&overlay(), false);
    assert_eq!(
        serde_json::to_value(&without).unwrap()[0]["override_sorting"],
        json!(false)
    );
}

#[test]
fn a_screen_space_camera_canvas_names_the_planned_camera_component() {
    let canvas = CanvasFields {
        render_mode: 1,
        camera: ptr(0, 5),
        ..overlay()
    };
    let components = plan_canvases(&canvas, true);
    let [
        PlanComponent::Canvas { camera, .. },
        PlanComponent::Camera(_),
    ] = &components[..]
    else {
        panic!("the object has a canvas and a camera: {components:?}")
    };
    assert_eq!(*camera, Some([0, 1]));
}

#[test]
fn every_render_mode_maps_to_its_plan_name() {
    for (mode, name) in [
        (0, "ScreenSpaceOverlay"),
        (1, "ScreenSpaceCamera"),
        (2, "WorldSpace"),
    ] {
        let components = plan_canvases(
            &CanvasFields {
                render_mode: mode,
                ..overlay()
            },
            false,
        );
        let planned = serde_json::to_value(&components[0]).unwrap();
        assert_eq!(planned["render_mode"], name, "mode {mode}");
    }
}

/// A `Hud` script on the canvas's object with one field that references the canvas component.
fn hud_objects() -> Vec<ObjectData> {
    let mut script = ObjectWriter::new(false);
    script.string("Hud").unwrap().i32(0).bytes(&[0; 16]);
    script.string("Hud").unwrap().string("Example").unwrap();
    script.string("Example.Game.dll").unwrap();
    let mut behaviour = ObjectWriter::new(false);
    behaviour.pptr(ptr(0, 2)).u8(1).align().pptr(ptr(0, 6));
    behaviour.string("").unwrap().pptr(ptr(0, 4));
    vec![
        object(&TYPES, 5, ClassId::MONO_BEHAVIOUR, behaviour.finish()),
        object(&TYPES, 6, ClassId::MONO_SCRIPT, script.finish()),
    ]
}

#[test]
fn a_script_field_can_reference_the_canvas_component() {
    let dir = tempfile::tempdir().unwrap();
    let components = [ptr(0, 3), ptr(0, 4), ptr(0, 5)];
    write_scene(dir.path(), &overlay(), &components, hud_objects());
    let layouts = ScriptLayouts::new(vec![ScriptType {
        key: "Example.Game:Example.Hud".to_owned(),
        value_type: false,
        fields: vec![ScriptField {
            name: "canvas".to_owned(),
            ty: FieldType::Object("UnityEngine.Object".to_owned()),
        }],
    }]);
    let plan = plan_player_scene(dir.path(), "level0", &layouts).unwrap();
    let [
        PlanComponent::Canvas { .. },
        PlanComponent::Script { fields, .. },
    ] = &plan.objects[0].components[..]
    else {
        panic!(
            "the object has a canvas and a script: {:?}",
            plan.objects[0].components
        )
    };
    assert_eq!(*fields, json!({"canvas": {"$component": [0, 0]}}));
    assert_eq!(plan.differences, Vec::<String>::new());
}
