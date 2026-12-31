//! A player scene's `RenderSettings` object reaches the scene plan's environment beyond its ambient
//! light and reflection cubes: fog, the subtractive shadow colour, reflection bounces and
//! resolution, flares, the sun as a planned light component and the skybox as a planned material
//! asset. What the plan cannot name is null and listed in the differences.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};
#[path = "support/cube_bytes.rs"]
mod cube_bytes;
use cube_bytes::cube;
use std::path::Path;

use serde_json::{Value as Json, json};
use worldrunner_unity_import::player_plan::plan_player_scene;
use worldrunner_unity_serialized::{
    ClassId,
    object::PPtr,
    script_data::ScriptLayouts,
    write::{ObjectData, ObjectWriter},
};

#[path = "support/renderer_bytes.rs"]
mod renderer_bytes;
#[path = "support/shader_bytes/env.rs"]
mod shader_bytes;
use renderer_bytes::{
    Rig, Settings, distinct, filter_bytes, game_object, mesh_renderer_bytes, skinned_bytes,
    transform,
};
use shader_bytes::lit;

const TYPES: [ClassId; 10] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::LIGHT,
    ClassId::MESH_FILTER,
    ClassId::MESH_RENDERER,
    ClassId::SKINNED_MESH_RENDERER,
    ClassId::RENDER_SETTINGS,
    ClassId::SHADER,
    ClassId::MATERIAL,
    ClassId::CUBEMAP,
];

/// A directional light, enabled, with no cookie or flare.
fn light_bytes() -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, 0))
        .u8(1)
        .align()
        .i32(1)
        .floats(&[1.0, 0.5, 0.25, 1.0]);
    w.floats(&[2.0, 12.0, 30.0, 20.0]).floats(&[4.0, 4.0]);
    w.i32(0).i32(-1).i32(512).floats(&[0.75, 0.0625, 0.5, 0.25]);
    w.floats(&[0.0; 16]).u8(0).align();
    w.pptr(ptr(0, 0)).u8(0).align();
    w.i32(-1).i32(0).i32(2).i32(0).u8(0).align();
    w.pptr(ptr(0, 0))
        .i32(0)
        .u32(0xff)
        .u32(3)
        .i32(2)
        .i32(0)
        .floats(&[1.0, 1.0])
        .f32(1.5);
    w.f32(5_000.0)
        .u8(1)
        .align()
        .floats(&[0.0; 4])
        .bytes(&[0, 0, 0])
        .align();
    w.i32(0).f32(1.0).u8(0).align();
    w.finish()
}

/// A material with the texture slots `textures` and no properties or keywords.
fn material(name: &str, shader: PPtr, textures: &[(&str, PPtr)]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.string(name).unwrap().pptr(shader);
    w.i32(0).i32(0);
    w.u32(4).u8(1).u8(0).align().i32(-1);
    w.i32(0).i32(0).i32(i32::try_from(textures.len()).unwrap());
    for &(slot, texture) in textures {
        w.string(slot).unwrap().pptr(texture);
        w.floats(&[1.0, 1.0]).floats(&[0.0, 0.0]);
    }
    w.i32(0).i32(0).i32(0).i32(0);
    w.finish()
}

/// The 27 probe coefficients, `0.5 * i` for slot `i`.
fn probe() -> [f32; 27] {
    std::array::from_fn(|i| 0.5 * f32::from(u8::try_from(i).unwrap()))
}

/// A `RenderSettings` object whose sun and skybox are the given references.
fn render_settings_bytes(sun: PPtr, skybox: PPtr) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.u8(1).align().floats(&[0.125, 0.25, 0.375, 0.5]).i32(3);
    w.floats(&[0.0625, 10.0, 300.0]);
    w.floats(&[1.0, 0.875, 0.75, 0.625])
        .floats(&[0.5, 0.4375, 0.375, 0.3125]);
    w.floats(&[0.25, 0.125, 0.0625, 0.03125]).f32(1.25).i32(1);
    w.floats(&[0.5, 0.75, 0.875, 1.0]).pptr(skybox);
    w.floats(&[0.5, 1.5, 0.75]).pptr(ptr(0, 0)).pptr(ptr(0, 0));
    w.i32(0).i32(256).i32(3).f32(0.875).pptr(ptr(0, 0));
    w.floats(&probe()).pptr(ptr(0, 0)).pptr(sun);
    w.floats(&[0.0; 4]).u8(0);
    w.finish()
}

/// The scene file's objects: `Lamp` (component 0 a light, component 1 a mesh renderer drawing the
/// material `Sky`) and `Body` with a mesh filter and a skinned renderer without materials.
fn scene_objects() -> Vec<ObjectData> {
    vec![
        object(
            &TYPES,
            2,
            ClassId::GAME_OBJECT,
            game_object("Lamp", &[ptr(0, 3), ptr(0, 4), ptr(0, 5)]),
        ),
        object(&TYPES, 3, ClassId::TRANSFORM, transform(2, ptr(0, 0), &[])),
        object(&TYPES, 4, ClassId::LIGHT, light_bytes()),
        object(
            &TYPES,
            5,
            ClassId::MESH_RENDERER,
            mesh_renderer_bytes(2, &distinct(), &[ptr(1, 10)]),
        ),
        object(
            &TYPES,
            7,
            ClassId::GAME_OBJECT,
            game_object("Body", &[ptr(0, 8), ptr(0, 12), ptr(0, 13)]),
        ),
        object(&TYPES, 8, ClassId::TRANSFORM, transform(7, ptr(0, 0), &[])),
        object(&TYPES, 12, ClassId::MESH_FILTER, filter_bytes(7, ptr(0, 0))),
        object(
            &TYPES,
            13,
            ClassId::SKINNED_MESH_RENDERER,
            skinned_bytes(
                7,
                &Settings {
                    enabled: true,
                    ..distinct()
                },
                ptr(0, 0),
                &[ptr(0, 0)],
                &Rig::default(),
            ),
        ),
    ]
}

/// The shared assets: the material `Sky`, and three materials nothing draws: `Spare`, `Dusk` with
/// the cube `Dome`, and `Dawn` with the cube `Flat` of one face.
fn shared_assets() -> Vec<ObjectData> {
    let sky = |id: i64, name: &str, textures: &[(&str, PPtr)]| {
        let bytes = material(name, ptr(0, 9), textures);
        object(&TYPES, id, ClassId::MATERIAL, bytes)
    };
    vec![
        object(&TYPES, 9, ClassId::SHADER, lit()),
        sky(10, "Sky", &[]),
        sky(11, "Spare", &[]),
        object(&TYPES, 12, ClassId::CUBEMAP, cube("Dome", 6, &[7; 96])),
        sky(13, "Dusk", &[("_Tex", ptr(0, 12))]),
        object(&TYPES, 14, ClassId::CUBEMAP, cube("Flat", 1, &[7; 16])),
        sky(15, "Dawn", &[("_Tex", ptr(0, 14))]),
    ]
}

/// Writes the scene `level0` with the given `RenderSettings`, and its shared assets.
fn write_scene(dir: &Path, settings: Option<Vec<u8>>) {
    let mut objects = scene_objects();
    objects.extend(settings.map(|bytes| object(&TYPES, 6, ClassId::RENDER_SETTINGS, bytes)));
    write_file(
        dir,
        "level0",
        &TYPES,
        None,
        objects,
        &["sharedassets0.assets"],
    );
    write_file(
        dir,
        "sharedassets0.assets",
        &TYPES,
        None,
        shared_assets(),
        &[],
    );
}

fn plan(settings: Option<Vec<u8>>) -> (Json, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    write_scene(dir.path(), settings);
    let plan = plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap();
    (serde_json::to_value(&plan).unwrap(), plan.differences)
}

fn expected(sun: &Json, skybox: &Json) -> Json {
    json!({
        "ambient_mode": 1, "ambient_sky": [1.0, 0.875, 0.75, 0.625],
        "ambient_equator": [0.5, 0.4375, 0.375, 0.3125],
        "ambient_ground": [0.25, 0.125, 0.0625, 0.03125],
        "ambient_intensity": 1.25, "ambient_probe": probe().map(f64::from),
        "reflection_mode": 0, "reflection_intensity": 0.875,
        "custom_reflection": null, "skybox_reflection": null,
        "reflection_bounces": 3, "reflection_resolution": 256,
        "fog_enabled": true, "fog_color": [0.125, 0.25, 0.375, 0.5], "fog_mode": 3,
        "fog_density": 0.0625, "fog_start": 10.0, "fog_end": 300.0,
        "subtractive_shadow_color": [0.5, 0.75, 0.875, 1.0],
        "halo_strength": 0.5, "flare_strength": 1.5, "flare_fade_speed": 0.75,
        "sun": sun, "skybox_material": skybox,
    })
}

#[test]
fn carries_the_scene_settings_with_the_sun_light_and_the_planned_skybox() {
    let (json, differences) = plan(Some(render_settings_bytes(ptr(0, 4), ptr(1, 10))));
    let sky = json["assets"]
        .as_array()
        .unwrap()
        .iter()
        .position(|asset| asset["type"] == "Material" && asset["name"] == "Sky")
        .unwrap();
    assert_eq!(json["objects"][0]["components"][0]["type"], "Light");
    assert_eq!(json["environment"], expected(&json!([0, 0]), &json!(sky)));
    assert_eq!(differences, Vec::<String>::new());
}

#[test]
fn a_sun_that_is_not_a_planned_light_is_null_and_listed() {
    for sun in [ptr(0, 5), ptr(1, 4), ptr(0, 99)] {
        let (json, differences) = plan(Some(render_settings_bytes(sun, ptr(0, 0))));
        assert_eq!(json["environment"]["sun"], Json::Null, "{sun:?}");
        let listed: Vec<_> = differences
            .iter()
            .filter(|line| line.starts_with("render settings: the sun"))
            .collect();
        assert_eq!(listed.len(), 1, "{sun:?}: {differences:?}");
    }
}

/// The planned skybox material of a scene whose settings name `skybox`, with the plan's assets
/// and differences.
fn planned_sky(skybox: PPtr) -> (Json, usize, Vec<Json>, Vec<String>) {
    let (json, differences) = plan(Some(render_settings_bytes(ptr(0, 0), skybox)));
    let assets = json["assets"].as_array().unwrap().clone();
    let index = json["environment"]["skybox_material"]
        .as_u64()
        .unwrap_or_else(|| panic!("no planned skybox material: {differences:?}"));
    let index = usize::try_from(index).unwrap();
    let sky = assets[index].clone();
    assert_eq!(sky["type"], "Material");
    (sky, index, assets, differences)
}

#[test]
fn a_skybox_no_renderer_draws_with_is_planned_and_shares_its_shader() {
    let (sky, sky_index, assets, differences) = planned_sky(ptr(1, 11));
    assert_eq!(sky["name"], "Spare");
    let shader_index = usize::try_from(sky["shader"].as_u64().unwrap()).unwrap();
    assert_eq!(assets[shader_index]["type"], "Shader");
    assert!(
        shader_index < sky_index,
        "{shader_index} must precede {sky_index}"
    );
    assert_eq!(
        assets
            .iter()
            .filter(|asset| asset["type"] == "Shader")
            .count(),
        1
    );
    assert_eq!(differences, Vec::<String>::new());
}

#[test]
fn a_skybox_material_binds_its_planned_cubemap() {
    let (sky, sky_index, assets, differences) = planned_sky(ptr(1, 13));
    assert_eq!(sky["name"], "Dusk");
    let slot = &sky["textures"][0];
    assert_eq!(slot.get("name"), Some(&json!("_Tex")));
    assert!(slot.get("texture").is_some(), "loader requires texture");
    assert_eq!(slot.get("unsent"), None);
    let cube_index = usize::try_from(slot["texture"].as_u64().unwrap()).unwrap();
    assert!(
        cube_index < sky_index,
        "{cube_index} must precede {sky_index}"
    );
    let cube = &assets[cube_index];
    assert_eq!(
        (&cube["type"], &cube["name"]),
        (&json!("Cubemap"), &json!("Dome"))
    );
    assert_eq!(differences, Vec::<String>::new());
}

#[test]
fn a_skybox_cubemap_without_six_faces_is_unsent_and_listed() {
    let (sky, _, _, differences) = planned_sky(ptr(1, 15));
    let slot = &sky["textures"][0];
    assert_eq!(
        slot.get("name"),
        Some(&json!("_Tex")),
        "loader requires slot name"
    );
    assert_eq!(slot.get("texture"), Some(&Json::Null));
    assert_eq!(slot.get("unsent"), Some(&json!(true)));
    assert_eq!(differences.len(), 1, "{differences:?}");
    assert_eq!(
        differences[0],
        "material Dawn: texture slots _Tex bind unsent: resource cubemap Flat: 1 images of 2x2 are not six square faces"
    );
}

#[test]
fn a_skybox_that_is_missing_or_not_a_material_is_null_and_listed() {
    for skybox in [ptr(1, 9), ptr(1, 99), ptr(0, 99)] {
        let (json, differences) = plan(Some(render_settings_bytes(ptr(0, 0), skybox)));
        assert_eq!(
            json["environment"]["skybox_material"],
            Json::Null,
            "{skybox:?}"
        );
        let listed: Vec<_> = differences
            .iter()
            .filter(|line| line.starts_with("render settings: the skybox material"))
            .collect();
        assert_eq!(listed.len(), 1, "{skybox:?}: {differences:?}");
    }
}

#[test]
fn no_sun_and_no_skybox_are_null_and_list_nothing() {
    let (json, differences) = plan(Some(render_settings_bytes(ptr(0, 0), ptr(0, 0))));
    assert_eq!(json["environment"], expected(&Json::Null, &Json::Null));
    assert_eq!(differences, Vec::<String>::new());
}

#[test]
fn a_scene_without_a_render_settings_object_has_no_environment() {
    let (json, _) = plan(None);
    assert!(json.get("environment").is_none());
}

/// Writes a renderer-used material whose shader and named texture slots have the given refs.
fn write_role_scene(dir: &Path, shader: PPtr, textures: &[(&str, PPtr)]) {
    write_file(
        dir,
        "level0",
        &TYPES,
        None,
        scene_objects(),
        &["sharedassets0.assets"],
    );
    write_file(
        dir,
        "sharedassets0.assets",
        &TYPES,
        None,
        vec![
            object(&TYPES, 9, ClassId::SHADER, lit()),
            object(
                &TYPES,
                10,
                ClassId::MATERIAL,
                material("Role", shader, textures),
            ),
            object(
                &TYPES,
                11,
                ClassId::MATERIAL,
                material("Other", ptr(0, 9), &[]),
            ),
            object(&TYPES, 12, ClassId::CUBEMAP, cube("Dome", 6, &[7; 96])),
        ],
        &[],
    );
}

/// The renderer-used role material, its planned assets and the plan's differences.
fn planned_role(shader: PPtr, textures: &[(&str, PPtr)]) -> (Json, Vec<Json>, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    write_role_scene(dir.path(), shader, textures);
    let plan = plan_player_scene(dir.path(), "level0", &ScriptLayouts::new(Vec::new())).unwrap();
    let json = serde_json::to_value(&plan).unwrap();
    let assets = json["assets"].as_array().unwrap().clone();
    let role = assets
        .iter()
        .find(|asset| asset["type"] == "Material" && asset["name"] == "Role")
        .unwrap()
        .clone();
    (role, assets, plan.differences)
}

#[test]
fn a_cubemap_reference_is_valid_only_in_the_texture_role() {
    let (role, assets, differences) =
        planned_role(ptr(0, 12), &[("_Tex", ptr(0, 12)), ("_Empty", ptr(0, 0))]);
    assert_eq!(role["shader"], Json::Null);
    assert_eq!(role["textures"][0]["name"], "_Tex");
    assert_eq!(role["textures"][0].get("unsent"), None);
    let cube_index = usize::try_from(role["textures"][0]["texture"].as_u64().unwrap()).unwrap();
    assert_eq!(assets[cube_index]["type"], "Cubemap");
    assert_eq!(assets[cube_index]["name"], "Dome");
    assert_eq!(
        assets
            .iter()
            .filter(|asset| asset["type"] == "Cubemap")
            .count(),
        1
    );
    assert_eq!(role["textures"][1]["texture"], Json::Null);
    assert_eq!(role["textures"][1].get("unsent"), None);
    let lines: Vec<_> = differences
        .iter()
        .filter(|line| line.starts_with("material Role:"))
        .collect();
    assert_eq!(lines.len(), 1, "{differences:?}");
    assert!(lines[0].starts_with("material Role: shader "));
}

#[test]
fn a_material_named_in_either_role_is_refused_and_not_planned() {
    let (role, assets, differences) = planned_role(ptr(0, 11), &[("_Tex", ptr(0, 11))]);
    assert_eq!(role["shader"], Json::Null);
    assert_eq!(role["textures"][0]["texture"], Json::Null);
    assert_eq!(role["textures"][0]["unsent"], true);
    assert!(
        assets.iter().all(|asset| asset["name"] != "Other"),
        "{assets:?}"
    );
    let lines = differences
        .iter()
        .filter(|line| line.starts_with("material Role:"))
        .count();
    assert_eq!(lines, 2, "{differences:?}");
}

#[test]
fn a_shader_reference_is_unsent_only_in_the_texture_role() {
    let (role, assets, differences) =
        planned_role(ptr(0, 9), &[("_Tex", ptr(0, 9)), ("_Empty", ptr(0, 0))]);
    let shader_index = usize::try_from(role["shader"].as_u64().unwrap()).unwrap();
    assert_eq!(assets[shader_index]["type"], "Shader");
    assert_eq!(role["textures"][0]["name"], "_Tex");
    assert_eq!(role["textures"][0]["texture"], Json::Null);
    assert_eq!(role["textures"][0]["unsent"], true);
    assert_eq!(role["textures"][1]["texture"], Json::Null);
    assert_eq!(role["textures"][1].get("unsent"), None);
    assert_eq!(
        assets
            .iter()
            .filter(|asset| asset["type"] == "Shader")
            .count(),
        1
    );
    let lines: Vec<_> = differences
        .iter()
        .filter(|line| line.starts_with("material Role:"))
        .collect();
    assert_eq!(lines.len(), 1, "{differences:?}");
    assert!(lines[0].starts_with("material Role: texture slots _Tex bind unsent:"));
}
