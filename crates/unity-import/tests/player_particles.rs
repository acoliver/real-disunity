//! Particle component planning from synthetic serialized objects.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, write_file};

#[path = "../../unity-serialized/tests/support/writer.rs"]
mod particle_writer;
use particle_writer::{BurstSpec, CurveSpec, Key};
#[path = "../../unity-serialized/tests/particle_cases/system_support.rs"]
mod system_support;

use serde_json::{Value, json};
use worldrunner_unity_import::{plan::ScenePlan, player_plan::plan_player_scene};
use worldrunner_unity_serialized::{
    ClassId, object::PPtr, script_data::ScriptLayouts, write::ObjectWriter,
};

const fn ptr(path_id: i64) -> PPtr {
    PPtr {
        file_id: 0,
        path_id,
    }
}
const fn external_ptr(file_id: i32, path_id: i64) -> PPtr {
    PPtr { file_id, path_id }
}
fn c(max: f32, min: f32) -> CurveSpec {
    CurveSpec::constant(max, min)
}
fn white() -> GradientSpec {
    GradientSpec::white()
}
fn key(time: f32, value: f32, in_slope: f32, out_slope: f32) -> Key {
    Key {
        time,
        value,
        in_slope,
        out_slope,
        weighted_mode: 0,
        in_weight: 0.0,
        out_weight: 0.0,
    }
}

fn system_bytes(spec: &system_support::SystemSpec) -> Vec<u8> {
    system_support::system_bytes(spec)
}

fn renderer_bytes(mesh: PPtr, material: PPtr) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(4)).u8(1).bytes(&[0; 12]).align();
    w.i16(0).align().f32(0.0).u32(0).i32(0);
    w.u16(0).u16(0).floats(&[0.0; 4]).floats(&[0.0; 4]);
    w.pptrs(&[material]).unwrap();
    w.u16(0)
        .u16(0)
        .pptr(ptr(0))
        .pptr(ptr(0))
        .pptr(ptr(0))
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

fn scene(system: Vec<u8>, renderer: Vec<u8>) -> tempfile::TempDir {
    let types = [
        ClassId::GAME_OBJECT,
        ClassId::TRANSFORM,
        ClassId::PARTICLE_SYSTEM,
        ClassId::PARTICLE_SYSTEM_RENDERER,
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut go = ObjectWriter::new(false);
    go.pptrs(&[ptr(2), ptr(3), ptr(4)])
        .unwrap()
        .u32(0)
        .string("Particles")
        .unwrap()
        .u16(0)
        .u8(1);
    let mut transform = ObjectWriter::new(false);
    transform
        .pptr(ptr(1))
        .floats(&[0.0, 0.0, 0.0, 1.0])
        .floats(&[0.0; 3])
        .floats(&[1.0; 3])
        .pptrs(&[])
        .unwrap()
        .pptr(ptr(0));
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
    dir
}
fn planned(spec: system_support::SystemSpec, renderer: Vec<u8>) -> ScenePlan {
    let dir = scene(system_bytes(&spec), renderer);
    plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap()
}
fn default_spec() -> system_support::SystemSpec {
    system_support::system_spec(Vec::new(), Vec::new(), Vec::new())
}
fn component(plan: &ScenePlan, index: usize) -> Value {
    serde_json::to_value(&plan.objects[0].components[index]).unwrap()
}
fn has_difference(plan: &ScenePlan, fragment: &str) -> bool {
    plan.differences
        .iter()
        .any(|difference| difference.contains(fragment))
}

#[test]
fn plans_system_fields_and_curve_values() {
    let mut spec = default_spec();
    spec.start_lifetime =
        CurveSpec::curved(1, 2.5, 1.5, vec![key(0.25, 0.75, -1.0, 1.0)], Vec::new());
    let plan = planned(spec, renderer_bytes(ptr(0), ptr(0)));
    let system = component(&plan, 0);
    assert_eq!(system["type"], "ParticleSystem");
    assert_eq!(system["duration"], 2.5);
    assert_eq!(system["simulation_speed"], 0.75);
    assert_eq!(system["shape_enabled"], true);
    assert_eq!(
        system["start_lifetime"]["max_curve"]["keys"][0]["time"],
        0.25
    );
    assert_eq!(
        system["start_lifetime"]["max_curve"]["keys"][0]["value"],
        0.75
    );
}

#[test]
fn plans_renderer_fields_and_material_slots() {
    let plan = planned(default_spec(), renderer_bytes(ptr(0), ptr(0)));
    let renderer = component(&plan, 1);
    assert_eq!(renderer["type"], "ParticleSystemRenderer");
    assert_eq!(renderer["max_particle_size"], 0.5);
    assert_eq!(renderer["materials"], json!([null]));
}

#[test]
fn plans_burst_fields() {
    let mut spec = default_spec();
    spec.bursts.push(BurstSpec {
        time: 0.25,
        count: c(7.0, 3.0),
        cycles: 2,
        interval: 0.5,
        probability: 0.75,
    });
    let system = component(&planned(spec, renderer_bytes(ptr(0), ptr(0))), 0);
    assert_eq!(system["bursts"][0]["time"], 0.25);
    assert_eq!(system["bursts"][0]["count"]["scalar_max"], 7.0);
    assert_eq!(system["bursts"][0]["cycles"], 2);
    assert_eq!(system["bursts"][0]["interval"], 0.5);
    assert_eq!(system["bursts"][0]["probability"], 0.75);
}

#[test]
fn missing_renderer_mesh_is_reported() {
    let plan = planned(default_spec(), renderer_bytes(external_ptr(1, 98), ptr(0)));
    assert_eq!(
        component(&plan, 1)["meshes"],
        json!([null, null, null, null])
    );
    assert!(has_difference(
        &plan,
        "ParticleSystemRenderer mesh references object 98"
    ));
}

#[test]
fn disabled_unplanned_modules_add_no_difference() {
    let mut spec = default_spec();
    spec.velocity_enabled = false;
    spec.start_rotation_x = c(0.0, 0.0);
    spec.start_rotation_y = c(0.0, 0.0);
    let plan = planned(spec, renderer_bytes(ptr(0), ptr(0)));
    assert!(plan.differences.is_empty(), "{:?}", plan.differences);
}

#[test]
fn enabled_collision_is_reported() {
    let mut spec = default_spec();
    spec.collision_enabled = true;
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "collision module is not planned"
    ));
}
#[test]
fn enabled_trails_are_reported() {
    let mut spec = default_spec();
    spec.trails_enabled = true;
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "trails module is not planned"
    ));
}
#[test]
fn enabled_rotation_by_speed_is_reported() {
    let mut spec = default_spec();
    spec.rotation_by_speed_enabled = true;
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "rotation by speed module is not planned"
    ));
}
#[test]
fn enabled_color_by_speed_is_reported() {
    let mut spec = default_spec();
    spec.color_by_speed_enabled = true;
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "color by speed module is not planned"
    ));
}
#[test]
fn enabled_unidentified_module_is_reported() {
    let mut spec = default_spec();
    spec.unidentified_enabled = true;
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "unidentified particle module is enabled"
    ));
}
#[test]
fn enabled_velocity_world_space_is_reported() {
    let mut spec = default_spec();
    spec.velocity_enabled = true;
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "velocity over lifetime world space is unknown"
    ));
}
#[test]
fn enabled_force_world_space_is_reported() {
    let mut spec = default_spec();
    spec.force_enabled = true;
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "force over lifetime world space is unknown"
    ));
}
#[test]
fn nonzero_start_rotation_x_is_reported() {
    let mut spec = default_spec();
    spec.start_rotation_x = c(0.25, 0.0);
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "start rotation x/y are not planned"
    ));
}
#[test]
fn nonzero_start_rotation_y_is_reported() {
    let mut spec = default_spec();
    spec.start_rotation_y = c(0.25, 0.0);
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "start rotation x/y are not planned"
    ));
}
#[test]
fn custom_space_null_reference_is_reported() {
    let mut spec = default_spec();
    spec.simulation_space = 2;
    spec.custom_space = ptr(0);
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "custom simulation space is outside the planned hierarchy"
    ));
}
#[test]
fn custom_space_outside_hierarchy_is_reported() {
    let mut spec = default_spec();
    spec.simulation_space = 2;
    spec.custom_space = external_ptr(1, 99);
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "custom simulation space is outside the planned hierarchy"
    ));
}
#[test]
fn missing_renderer_material_is_reported() {
    let plan = planned(default_spec(), renderer_bytes(ptr(0), external_ptr(1, 77)));
    assert!(has_difference(
        &plan,
        "ParticleSystemRenderer material references object 77"
    ));
}

#[test]
fn initial_size_3d_flag_is_planned() {
    let mut spec = default_spec();
    spec.size_3d = true;
    assert_eq!(
        component(&planned(spec, renderer_bytes(ptr(0), ptr(0))), 0)["size_3d"],
        true
    );
}
#[test]
fn initial_size_3d_false_is_planned() {
    let plan = planned(default_spec(), renderer_bytes(ptr(0), ptr(0)));
    assert_eq!(component(&plan, 0)["size_3d"], false);
}
#[test]
fn gradient_key_counts_are_planned() {
    let mut spec = default_spec();
    spec.start_color.color_key_count = 3;
    spec.start_color.alpha_key_count = 4;
    let gradient =
        component(&planned(spec, renderer_bytes(ptr(0), ptr(0))), 0)["start_color"]["max_gradient"]
            .clone();
    assert_eq!(gradient["color_key_count"], 3);
    assert_eq!(gradient["alpha_key_count"], 4);
}

#[test]
fn constant_start_rotation_ignores_minimum_value() {
    let mut spec = default_spec();
    spec.start_rotation_x = c(0.0, 0.0698);
    spec.start_rotation_y = c(0.0, 0.0);
    assert!(!has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "start rotation"
    ));
}
#[test]
fn two_zero_random_start_rotations_add_no_difference() {
    let mut spec = default_spec();
    spec.start_rotation_x = CurveSpec::constant(0.0, 0.0);
    spec.start_rotation_x.mode = 3;
    spec.start_rotation_y = CurveSpec::constant(0.0, 0.0);
    spec.start_rotation_y.mode = 3;
    assert!(!has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "start rotation"
    ));
}
#[test]
fn random_start_rotation_with_nonzero_value_is_reported() {
    let mut spec = default_spec();
    spec.start_rotation_x = CurveSpec::constant(0.0, 0.5);
    spec.start_rotation_x.mode = 3;
    spec.start_rotation_y = c(0.0, 0.0);
    assert!(has_difference(
        &planned(spec, renderer_bytes(ptr(0), ptr(0))),
        "start rotation x/y are not planned"
    ));
}
