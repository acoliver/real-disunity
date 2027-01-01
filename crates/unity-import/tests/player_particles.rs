//! Particle component planning from synthetic serialized objects.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr as external_ptr, write_file};

#[path = "../../unity-serialized/tests/support/writer.rs"]
mod particle_writer;
use particle_writer::{
    BurstSpec, CurveSpec, GradientSpec, Key, bursts, minmax_curve, minmax_gradient, refs,
};
#[path = "../../unity-serialized/tests/particle_cases/system_support.rs"]
mod system_support;
use system_support::OptionalModule;

#[path = "support/mesh_bytes.rs"]
mod mesh_bytes;
#[path = "support/shader_bytes/env.rs"]
mod particle_shader_bytes;

use serde_json::{Value, json};
use worldrunner_unity_import::{
    plan::ScenePlan,
    player_plan::plan_player_scene,
    player_resources::{ResourceAsset, plan_player_resources},
};
use worldrunner_unity_serialized::{
    ClassId, object::PPtr, script_data::ScriptLayouts, write::ObjectWriter,
};

const fn ptr(path_id: i64) -> PPtr {
    PPtr {
        file_id: 0,
        path_id,
    }
}
fn c(max: f32, min: f32) -> CurveSpec {
    CurveSpec::constant(max, min)
}
fn white() -> GradientSpec {
    GradientSpec::white()
}
fn system_bytes(spec: &system_support::SystemSpec) -> Vec<u8> {
    system_support::system_bytes(spec)
}

fn renderer_bytes(mesh: PPtr, material: PPtr) -> Vec<u8> {
    renderer_bytes_with_streams(mesh, material, &[], [0.0; 4])
}

fn renderer_bytes_with_streams(
    mesh: PPtr,
    material: PPtr,
    streams: &[u8],
    weights: [f32; 4],
) -> Vec<u8> {
    renderer_bytes_with_meshes([mesh; 4], material, streams, weights)
}

fn renderer_bytes_with_meshes(
    meshes: [PPtr; 4],
    material: PPtr,
    streams: &[u8],
    weights: [f32; 4],
) -> Vec<u8> {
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
    w.i32(i32::try_from(streams.len()).unwrap());
    for stream in streams {
        w.u8(*stream);
    }
    w.align().u32(0).i32(0);
    for mesh in meshes {
        w.pptr(mesh);
    }
    w.floats(&weights);
    w.finish()
}

fn scene(system: Vec<u8>, renderer: Vec<u8>, externals: &[&str]) -> tempfile::TempDir {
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
        dir.path(),
        "level0",
        &types,
        None,
        vec![
            object(&types, 1, ClassId::GAME_OBJECT, go.finish()),
            object(&types, 2, ClassId::TRANSFORM, transform.finish()),
            object(&types, 3, ClassId::PARTICLE_SYSTEM, system),
            object(&types, 4, ClassId::PARTICLE_SYSTEM_RENDERER, renderer),
        ],
        externals,
    );
    dir
}
fn planned(spec: &system_support::SystemSpec, renderer: Vec<u8>) -> ScenePlan {
    let dir = scene(system_bytes(spec), renderer, &[]);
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
    spec.start_lifetime = CurveSpec::curved(
        1,
        2.5,
        1.5,
        vec![Key {
            time: 0.25,
            value: 0.75,
            in_slope: -1.0,
            out_slope: 1.0,
            weighted_mode: 0,
            in_weight: 0.0,
            out_weight: 0.0,
        }],
        Vec::new(),
    );
    let plan = planned(&spec, renderer_bytes(ptr(0), ptr(0)));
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
    let plan = planned(&default_spec(), renderer_bytes(ptr(0), ptr(0)));
    let renderer = component(&plan, 1);
    assert_eq!(renderer["type"], "ParticleSystemRenderer");
    assert_eq!(renderer["max_particle_size"], 0.5);
    assert_eq!(renderer["materials"], json!([null]));
}

#[test]
fn plans_renderer_vertex_streams_and_mesh_weights() {
    let bytes = renderer_bytes_with_streams(ptr(0), ptr(0), &[3, 1, 4], [0.5, 0.25, 2.0, 4.0]);
    let renderer = component(&planned(&default_spec(), bytes), 1);
    assert_eq!(renderer["vertex_streams"], json!([3, 1, 4]));
    assert_eq!(renderer["mesh_weights"], json!([0.5, 0.25, 2.0, 4.0]));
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
    let system = component(&planned(&spec, renderer_bytes(ptr(0), ptr(0))), 0);
    assert_eq!(system["bursts"][0]["time"], 0.25);
    assert_eq!(system["bursts"][0]["count"]["scalar_max"], 7.0);
    assert_eq!(system["bursts"][0]["count"]["scalar_min"], 3.0);
    assert_eq!(system["bursts"][0]["cycles"], 2);
    assert_eq!(system["bursts"][0]["interval"], 0.5);
    assert_eq!(system["bursts"][0]["probability"], 0.75);
}

#[test]
fn missing_renderer_mesh_is_reported() {
    let plan = planned(&default_spec(), renderer_bytes(external_ptr(1, 98), ptr(0)));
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
    spec.enabled_modules.clear();
    spec.start_rotation_x = c(0.0, 0.0);
    spec.start_rotation_y = c(0.0, 0.0);
    let plan = planned(&spec, renderer_bytes(ptr(0), ptr(0)));
    assert!(plan.differences.is_empty(), "{:?}", plan.differences);
}

#[test]
fn enabled_collision_is_reported() {
    let mut spec = default_spec();
    spec.enabled_modules.push(OptionalModule::Collision);
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "collision module is not planned"
    ));
}
#[test]
fn enabled_trails_are_reported() {
    let mut spec = default_spec();
    spec.enabled_modules.push(OptionalModule::Trails);
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "trails module is not planned"
    ));
}
#[test]
fn enabled_rotation_by_speed_is_reported() {
    let mut spec = default_spec();
    spec.enabled_modules.push(OptionalModule::RotationBySpeed);
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "rotation by speed module is not planned"
    ));
}
#[test]
fn enabled_color_by_speed_is_reported() {
    let mut spec = default_spec();
    spec.enabled_modules.push(OptionalModule::ColorBySpeed);
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "color by speed module is not planned"
    ));
}
#[test]
fn enabled_unidentified_module_is_reported() {
    let mut spec = default_spec();
    spec.enabled_modules.push(OptionalModule::Unidentified);
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "unidentified particle module is enabled"
    ));
}
#[test]
fn enabled_velocity_world_space_is_reported() {
    let mut spec = default_spec();
    spec.enabled_modules = vec![OptionalModule::Velocity];
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "velocity over lifetime world space is unknown"
    ));
}
#[test]
fn enabled_force_world_space_is_reported() {
    let mut spec = default_spec();
    spec.enabled_modules.push(OptionalModule::Force);
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "force over lifetime world space is unknown"
    ));
}
#[test]
fn nonzero_start_rotation_x_is_reported() {
    let mut spec = default_spec();
    spec.start_rotation_x = c(0.25, 0.0);
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "start rotation x/y are not planned"
    ));
}
#[test]
fn nonzero_start_rotation_y_is_reported() {
    let mut spec = default_spec();
    spec.start_rotation_y = c(0.25, 0.0);
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "start rotation x/y are not planned"
    ));
}
#[test]
fn custom_space_null_reference_is_reported() {
    let mut spec = default_spec();
    spec.simulation_space = 2;
    spec.custom_space = ptr(0);
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "custom simulation space is outside the planned hierarchy"
    ));
}
#[test]
fn custom_space_outside_hierarchy_is_reported() {
    let mut spec = default_spec();
    spec.simulation_space = 2;
    spec.custom_space = external_ptr(1, 99);
    assert!(has_difference(
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "custom simulation space is outside the planned hierarchy"
    ));
}
#[test]
fn custom_space_inside_hierarchy_is_planned() {
    let mut spec = default_spec();
    spec.simulation_space = 2;
    spec.custom_space = ptr(2);
    let plan = planned(&spec, renderer_bytes(ptr(0), ptr(0)));
    assert_eq!(component(&plan, 0)["custom_simulation_space"], 0);
    assert!(!has_difference(&plan, "custom simulation space"));
}
#[test]
fn missing_renderer_material_is_reported() {
    let plan = planned(&default_spec(), renderer_bytes(ptr(0), external_ptr(1, 77)));
    assert!(has_difference(
        &plan,
        "ParticleSystemRenderer material 0 references object 77"
    ));
}

#[test]
fn initial_size_3d_flag_is_planned() {
    let mut spec = default_spec();
    spec.size_3d = true;
    assert_eq!(
        component(&planned(&spec, renderer_bytes(ptr(0), ptr(0))), 0)["size_3d"],
        true
    );
}
#[test]
fn initial_size_3d_false_is_planned() {
    let plan = planned(&default_spec(), renderer_bytes(ptr(0), ptr(0)));
    assert_eq!(component(&plan, 0)["size_3d"], false);
}
#[test]
fn gradient_key_counts_are_planned() {
    let mut spec = default_spec();
    spec.start_color.color_key_count = 3;
    spec.start_color.alpha_key_count = 4;
    let gradient =
        component(&planned(&spec, renderer_bytes(ptr(0), ptr(0))), 0)["start_color"]["max_gradient"]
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
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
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
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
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
        &planned(&spec, renderer_bytes(ptr(0), ptr(0))),
        "start rotation x/y are not planned"
    ));
}

const RESOURCE_TYPES: [ClassId; 8] = [
    ClassId::RESOURCE_MANAGER,
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::PARTICLE_SYSTEM,
    ClassId::PARTICLE_SYSTEM_RENDERER,
    ClassId::MESH,
    ClassId::MATERIAL,
    ClassId::SHADER,
];

fn particle_resource_manager() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(1)
        .string("prefabs/particles")
        .unwrap()
        .pptr(external_ptr(1, 1));
    w.i32(0);
    w.finish()
}

fn particle_material() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string("ParticleMaterial").unwrap().pptr(ptr(12));
    w.i32(0).i32(0).u32(4).u8(1).u8(0).align().i32(2000);
    w.i32(0).i32(0).i32(0).i32(0).i32(0).i32(0).i32(0);
    w.finish()
}

fn particle_mesh() -> Vec<u8> {
    mesh_bytes::mesh_bytes(&mesh_bytes::MeshSpec {
        name: "ParticleMesh",
        sub_meshes: Vec::new(),
        compression: 0,
        index_format: 0,
        indices: Vec::new(),
        vertex_count: 0,
        channels: vec![[0; 4]; 14],
        vertex_data: Vec::new(),
        stream: (0, 0, ""),
        skin: mesh_bytes::SkinSpec::default(),
    })
}

fn particle_prefab_bytes() -> Vec<worldrunner_unity_serialized::write::ObjectData> {
    vec![
        object(&RESOURCE_TYPES, 1, ClassId::GAME_OBJECT, {
            let mut w = ObjectWriter::new(false);
            w.pptrs(&[ptr(2), ptr(3), ptr(4)]).unwrap();
            w.u32(0).string("Particles").unwrap().u16(0).u8(1);
            w.finish()
        }),
        object(&RESOURCE_TYPES, 2, ClassId::TRANSFORM, {
            let mut w = ObjectWriter::new(false);
            w.pptr(ptr(1)).floats(&[0.0, 0.0, 0.0, 1.0]);
            w.floats(&[0.0; 3]).floats(&[1.0; 3]);
            w.pptrs(&[]).unwrap().pptr(ptr(0));
            w.finish()
        }),
        object(
            &RESOURCE_TYPES,
            3,
            ClassId::PARTICLE_SYSTEM,
            system_bytes(&default_spec()),
        ),
        object(
            &RESOURCE_TYPES,
            4,
            ClassId::PARTICLE_SYSTEM_RENDERER,
            renderer_bytes(ptr(10), ptr(11)),
        ),
        object(&RESOURCE_TYPES, 10, ClassId::MESH, particle_mesh()),
        object(&RESOURCE_TYPES, 11, ClassId::MATERIAL, particle_material()),
        object(
            &RESOURCE_TYPES,
            12,
            ClassId::SHADER,
            particle_shader_bytes::lit(),
        ),
    ]
}

#[test]
fn particle_renderer_resolves_mesh_and_material_assets() {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        dir.path(),
        "globalgamemanagers",
        &RESOURCE_TYPES,
        None,
        vec![object(
            &RESOURCE_TYPES,
            20,
            ClassId::RESOURCE_MANAGER,
            particle_resource_manager(),
        )],
        &["resources.assets"],
    );
    write_file(
        dir.path(),
        "resources.assets",
        &RESOURCE_TYPES,
        None,
        particle_prefab_bytes(),
        &[],
    );
    let plan = plan_player_resources(
        dir.path(),
        &ScriptLayouts::new(Vec::new()),
        &dir.path().join("out"),
    )
    .unwrap();
    let prefab = plan.assets.iter().find_map(|asset| match asset {
        ResourceAsset::Prefab { plan, .. } => Some(plan),
        _ => None,
    });
    let prefab = prefab.expect("particle prefab asset");
    let json: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("out").join(prefab)).unwrap())
            .unwrap();
    let renderer = &json["objects"][0]["components"][1];
    assert_eq!(renderer["type"], "ParticleSystemRenderer");
    let mesh = plan
        .assets
        .iter()
        .position(|asset| matches!(asset, ResourceAsset::Mesh { .. }))
        .expect("particle mesh asset");
    let material = plan
        .assets
        .iter()
        .position(|asset| matches!(asset, ResourceAsset::Material { .. }))
        .expect("particle material asset");
    assert_eq!(renderer["meshes"], json!([mesh, mesh, mesh, mesh]));
    assert_eq!(renderer["materials"], json!([material]));
}

#[test]
fn a_scene_particle_renderer_names_the_built_in_mesh() {
    let dir = scene(
        system_bytes(&default_spec()),
        renderer_bytes(external_ptr(1, 10202), ptr(0)),
        &["Library/unity default resources"],
    );
    let plan = plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap();
    assert_eq!(
        serde_json::to_value(&plan.assets).unwrap(),
        json!([{"type": "PrimitiveMesh", "shape": "Cube"}])
    );
    assert_eq!(component(&plan, 1)["meshes"], json!([0, 0, 0, 0]));
    assert!(
        plan.differences.iter().all(|line| !line.contains("mesh")),
        "{:?}",
        plan.differences
    );

    let cube = external_ptr(1, 10202);
    let sphere = external_ptr(1, 10207);
    let shape = |name: &str| json!({"type": "PrimitiveMesh", "shape": name});
    let sparse = planned_particle_meshes([sphere, cube, ptr(0), sphere]);
    assert_eq!(
        serde_json::to_value(&sparse.assets).unwrap(),
        json!([shape("Sphere"), shape("Cube")])
    );
    assert_eq!(component(&sparse, 1)["meshes"], json!([0, 1, null, 0]));
    assert!(sparse.differences.is_empty(), "{:?}", sparse.differences);

    let mixed = planned_particle_meshes([cube, external_ptr(1, 10299), cube, sphere]);
    assert_eq!(
        serde_json::to_value(&mixed.assets).unwrap(),
        json!([shape("Cube"), shape("Sphere")])
    );
    assert_eq!(component(&mixed, 1)["meshes"], json!([0, null, 0, 1]));
    assert_eq!(
        mixed.differences,
        [
            "Particles: ParticleSystemRenderer mesh references object 10299 of file 1, which the plan does not hold"
        ]
    );
}

fn planned_particle_meshes(meshes: [PPtr; 4]) -> ScenePlan {
    let mut spec = default_spec();
    spec.enabled_modules.clear();
    spec.start_rotation_x = c(0.0, 0.0);
    spec.start_rotation_y = c(0.0, 0.0);
    let renderer = renderer_bytes_with_meshes(meshes, ptr(0), &[], [0.0; 4]);
    let dir = scene(
        system_bytes(&spec),
        renderer,
        &["Library/unity default resources"],
    );
    plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap()
}
