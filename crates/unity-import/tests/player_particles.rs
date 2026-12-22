//! Particle component planning from synthetic serialized objects.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, write_file};

#[path = "../../unity-serialized/tests/support/writer.rs"]
mod particle_writer;
use particle_writer::{
    BurstSpec, CurveSpec, GradientSpec, Key, bursts, minmax_curve, minmax_gradient, refs,
};
#[path = "../../unity-serialized/tests/particle_cases/system_support.rs"]
mod system_support;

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

fn system_bytes(bursts: Vec<BurstSpec>) -> Vec<u8> {
    system_support::system_bytes(&system_support::system_spec(bursts, Vec::new(), Vec::new()))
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

fn scene(system: Vec<u8>, renderer: Vec<u8>) -> (tempfile::TempDir, Vec<ClassId>) {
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
        .unwrap();
    go.u16(0).u8(1);
    let mut transform = ObjectWriter::new(false);
    transform.pptr(ptr(1)).floats(&[0.0, 0.0, 0.0, 1.0]);
    transform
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
    (dir, types.to_vec())
}

fn planned(system: Vec<u8>, renderer: Vec<u8>) -> worldrunner_unity_import::plan::ScenePlan {
    let (dir, _) = scene(system, renderer);
    plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap()
}

#[test]
fn system_and_renderer_are_planned_with_serialized_values() {
    let plan = planned(system_bytes(Vec::new()), renderer_bytes(ptr(0), ptr(0)));
    let components = &plan.objects[0].components;
    let system = serde_json::to_value(&components[0]).unwrap();
    let renderer = serde_json::to_value(&components[1]).unwrap();
    assert_eq!(system["type"], "ParticleSystem");
    assert_eq!(system["duration"], 2.5);
    assert_eq!(system["simulation_speed"], 0.75);
    assert_eq!(system["shape_enabled"], true);
    assert_eq!(renderer["type"], "ParticleSystemRenderer");
    assert_eq!(renderer["max_particle_size"], 0.5);
    assert_eq!(renderer["materials"], json!([null]));
}

#[test]
fn plans_bursts_and_renderer_mesh_references() {
    let burst = BurstSpec {
        time: 0.25,
        count: c(7.0, 3.0),
        cycles: 2,
        interval: 0.5,
        probability: 0.75,
    };
    let plan = planned(
        system_bytes(vec![burst]),
        renderer_bytes(external_ptr(1, 98), ptr(0)),
    );
    let system = serde_json::to_value(&plan.objects[0].components[0]).unwrap();
    let renderer = serde_json::to_value(&plan.objects[0].components[1]).unwrap();
    assert_eq!(system["bursts"][0]["time"], 0.25);
    assert_eq!(system["bursts"][0]["count"]["scalar_max"], 7.0);
    assert_eq!(system["bursts"][0]["cycles"], 2);
    assert_eq!(renderer["meshes"], json!([null, null, null, null]));
    assert!(
        plan.differences
            .iter()
            .any(|d| d.contains("mesh references object 98"))
    );
}

#[test]
fn disabled_unplanned_modules_add_no_difference() {
    let plan = planned(system_bytes(Vec::new()), renderer_bytes(ptr(0), ptr(0)));
    assert!(plan.differences.is_empty(), "{:?}", plan.differences);
}
