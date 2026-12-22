//! Particle component planning from synthetic serialized objects.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};

#[path = "../../unity-serialized/tests/support/writer.rs"]
mod particle_writer;
use particle_writer::{CurveSpec, GradientSpec, Key, minmax_curve, minmax_gradient};
use serde_json::json;
use worldrunner_unity_import::player_plan::plan_player_scene;
use worldrunner_unity_serialized::{
    ClassId, object::PPtr, script_data::ScriptLayouts, write::ObjectWriter,
};


fn c(max: f32, min: f32) -> CurveSpec {
    CurveSpec::constant(max, min)
}

fn white() -> GradientSpec {
    GradientSpec::white()
}

fn key(
    time: f32,
    value: f32,
    in_slope: f32,
    out_slope: f32,
    weighted_mode: i32,
    in_weight: f32,
    out_weight: f32,
) -> Key {
    Key {
        time,
        value,
        in_slope,
        out_slope,
        weighted_mode,
        in_weight,
        out_weight,
    }
}

fn system_bytes(custom: PPtr, collision: bool) -> Vec<u8> {
    let mut bytes = system_support::system_bytes(&system_support::system_spec(
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ));
    bytes[96..100].copy_from_slice(&2_i32.to_le_bytes());
    bytes[100..104].copy_from_slice(&custom.file_id.to_le_bytes());
    bytes[104..112].copy_from_slice(&custom.path_id.to_le_bytes());
    bytes[4752..4756].copy_from_slice(&i32::from(collision).to_le_bytes());
    bytes
}

fn renderer_bytes(mesh: PPtr, material: PPtr) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 4)).u8(1).bytes(&[0; 12]).align();
    w.i16(0).align().f32(0.0).u32(0).i32(0);
    w.u16(0).u16(0).floats(&[0.0; 4]).floats(&[0.0; 4]);
    w.pptrs(&[material]).unwrap();
    w.u16(0)
        .u16(0)
        .pptr(ptr(0, 0))
        .pptr(ptr(0, 0))
        .pptr(ptr(0, 0))
        .align();
    w.i32(0).i16(0).i16(0).i32(0);
    w.u8(0).bytes(&[0, 0]).u8(0).align();
    w.f32(0.0)
        .f32(0.5)
        .f32(0.0)
        .f32(1.0)
        .f32(2.0)
        .f32(0.0)
        .f32(0.0)
        .f32(0.0);
    w.i32(0)
        .floats(&[0.0; 3])
        .floats(&[0.0; 3])
        .u32(0)
        .f32(0.0)
        .f32(0.0);
    w.i32(0).u32(0).i32(0);
    for _ in 0..4 {
        w.pptr(mesh);
    }
    w.floats(&[0.0; 4]);
    w.finish()
}

fn scene(system: Vec<u8>, renderer: Vec<u8>) -> (tempfile::TempDir, Vec<ClassId>) {
    let types = [
        ClassId::GAME_OBJECT,
        ClassId::TRANSFORM,
        ClassId::PARTICLE_SYSTEM,
        ClassId::PARTICLE_SYSTEM_RENDERER,
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut go = ObjectWriter::new(false);
    go.pptrs(&[ptr(0, 2), ptr(0, 3), ptr(0, 4)])
        .unwrap()
        .u32(0)
        .string("Particles")
        .unwrap();
    go.u16(0).u8(1);
    let mut transform = ObjectWriter::new(false);
    transform.pptr(ptr(0, 1)).floats(&[0.0, 0.0, 0.0, 1.0]);
    transform
        .floats(&[0.0; 3])
        .floats(&[1.0; 3])
        .pptrs(&[])
        .unwrap()
        .pptr(ptr(0, 0));
    write_file(
        &dir.path(),
        "level0",
        &types,
        None,
        vec![
            object(&types, 1, ClassId::GAME_OBJECT, go.finish()),
            object(&types, 2, ClassId::TRANSFORM, transform.finish()),
            object(&types, 3, ClassId::PARTICLE_SYSTEM, system),
            object(&types, 4, ClassId::PARTICLE_SYSTEM_RENDERER, renderer),
        ],
        &[],
    );
    (dir, types.to_vec())
}

fn planned(system: Vec<u8>, renderer: Vec<u8>) -> worldrunner_unity_import::plan::ScenePlan {
    let (dir, _) = scene(system, renderer);
    plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap()
}

#[test]
fn system_and_renderer_are_planned_and_report_omitted_enabled_modules_and_references() {
    let missing_mesh = ptr(1, 99);
    let material = ptr(1, 98);
    let system = system_bytes(ptr(0, 900), true);
    let plan = planned(system, renderer_bytes(missing_mesh, material));
    let components = &plan.objects[0].components;
    assert_eq!(components[0]["type"], "ParticleSystem");
    assert_eq!(components[0]["duration"], 2.5);
    assert_eq!(components[0]["simulation_speed"], 0.75);
    assert_eq!(components[0]["shape_enabled"], true);
    assert_eq!(components[1]["type"], "ParticleSystemRenderer");
    assert_eq!(components[1]["max_particle_size"], 0.5);
    assert_eq!(components[1]["materials"], json!([null]));
    assert!(
        plan.differences
            .iter()
            .any(|d| d.contains("collision module is not planned")),
        "{:?}",
        plan.differences
    );
    assert!(
        plan.differences
            .iter()
            .any(|d| d.contains("custom simulation space")),
        "{:?}",
        plan.differences
    );
    assert!(
        plan.differences
            .iter()
            .any(|d| d.contains("mesh references object 99")),
        "{:?}",
        plan.differences
    );
    assert!(
        plan.differences
            .iter()
            .any(|d| d.contains("material 0 references object 98")),
        "{:?}",
        plan.differences
    );
}

#[test]
fn disabled_unplanned_modules_add_no_difference() {
    let plan = planned(
        system_bytes(ptr(0, 0), false),
        renderer_bytes(ptr(0, 0), ptr(0, 0)),
    );
    assert!(plan.differences.is_empty(), "{:?}", plan.differences);
    assert_eq!(plan.objects[0].components[1]["materials"], json!([null]));
}
