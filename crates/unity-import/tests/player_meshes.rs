//! `Mesh` assets that `MeshFilter` components of prefabs reference: each distinct mesh plans once
//! with its channels, sub-meshes and bounds, and its vertex and index data in a resource file.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};
use std::path::Path;

use serde_json::{Value as Json, json};
use worldrunner_unity_import::{
    PrimitiveShape,
    player_resources::{ResourceAsset, ResourcesPlan, plan_player_resources},
};
use worldrunner_unity_serialized::{
    ClassId,
    object::PPtr,
    script_data::ScriptLayouts,
    write::{ObjectData, ObjectWriter},
};

#[path = "support/mesh_bytes.rs"]
mod mesh_bytes;
use mesh_bytes::{Channel, MeshSpec, SkinSpec, mesh_bytes};

fn game_object(name: &str, components: &[PPtr]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptrs(components).unwrap().u32(0).string(name).unwrap();
    w.u16(0).u8(1);
    w.finish()
}

fn transform(game_object: i64, father: PPtr) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, game_object)).floats(&[0.0, 0.0, 0.0, 1.0]);
    w.floats(&[0.0; 3]).floats(&[1.0; 3]);
    w.pptrs(&[]).unwrap().pptr(father);
    w.finish()
}

fn filter_bytes(owner: i64, mesh: PPtr) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, owner)).pptr(mesh);
    w.finish()
}

const TYPES: [ClassId; 5] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::MESH_FILTER,
    ClassId::RESOURCE_MANAGER,
    ClassId::MESH,
];

fn f32s(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn u32s(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Four vertices in two streams: stream 0 holds 32-bit float positions and normals (stride 24),
/// stream 1 holds 16-bit float UVs and 8-bit colors (stride 8) and starts at the next 16-byte
/// boundary, byte 96.
fn two_stream_vertices() -> Vec<u8> {
    let positions = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
    ];
    let uv_halves: [[u16; 2]; 4] = [[0, 0], [0x3C00, 0], [0, 0x3C00], [0x3C00, 0x3C00]];
    let colors: [[u8; 4]; 4] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 0],
    ];
    let mut data = Vec::new();
    for position in positions {
        data.extend(f32s(&position));
        data.extend(f32s(&[0.0, 0.0, 1.0]));
    }
    for vertex in 0..4 {
        data.extend(uv_halves[vertex].iter().flat_map(|h| h.to_le_bytes()));
        data.extend(colors[vertex]);
    }
    data
}

fn two_stream_channels() -> Vec<Channel> {
    let mut channels = vec![[0, 0, 0, 0]; 14];
    channels[0] = [0, 0, 0, 3];
    channels[1] = [0, 12, 0, 3];
    channels[3] = [1, 4, 2, 4];
    channels[4] = [1, 0, 1, 2];
    channels
}

fn two_sub_meshes() -> MeshSpec {
    let indices: Vec<u8> = [0u16, 1, 2, 2, 1, 3]
        .iter()
        .flat_map(|i| i.to_le_bytes())
        .collect();
    MeshSpec {
        name: "Hex",
        sub_meshes: vec![[0, 3, 0, 0, 0, 4], [6, 3, 0, 0, 0, 4]],
        compression: 0,
        index_format: 0,
        indices,
        vertex_count: 4,
        channels: two_stream_channels(),
        vertex_data: two_stream_vertices(),
        stream: (0, 0, ""),
        skin: SkinSpec::default(),
    }
}

fn resource_manager(prefabs: &[(&str, i64)]) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.i32(i32::try_from(prefabs.len()).unwrap());
    for (path, id) in prefabs {
        w.string(path).unwrap().pptr(ptr(1, *id));
    }
    w.i32(0);
    w.finish()
}

/// Prefabs `rock` (game object 2) and `twin` (game object 5), each with a filter that names the
/// mesh object 10.
fn prefab_objects(mesh: Vec<u8>) -> Vec<ObjectData> {
    vec![
        object(
            &TYPES,
            2,
            ClassId::GAME_OBJECT,
            game_object("Rock", &[ptr(0, 3), ptr(0, 4)]),
        ),
        object(&TYPES, 3, ClassId::TRANSFORM, transform(2, ptr(0, 0))),
        object(&TYPES, 4, ClassId::MESH_FILTER, filter_bytes(2, ptr(0, 10))),
        object(
            &TYPES,
            5,
            ClassId::GAME_OBJECT,
            game_object("Twin", &[ptr(0, 6), ptr(0, 7)]),
        ),
        object(&TYPES, 6, ClassId::TRANSFORM, transform(5, ptr(0, 0))),
        object(&TYPES, 7, ClassId::MESH_FILTER, filter_bytes(5, ptr(0, 10))),
        object(&TYPES, 10, ClassId::MESH, mesh),
    ]
}

fn plan_prefabs(dir: &Path, mesh: Vec<u8>) -> ResourcesPlan {
    let managers = resource_manager(&[("prefabs/rock", 2), ("prefabs/twin", 5)]);
    write_file(
        dir,
        "globalgamemanagers",
        &TYPES,
        None,
        vec![object(&TYPES, 1, ClassId::RESOURCE_MANAGER, managers)],
        &["resources.assets"],
    );
    write_file(
        dir,
        "resources.assets",
        &TYPES,
        None,
        prefab_objects(mesh),
        &[],
    );
    plan_player_resources(dir, &ScriptLayouts::new(Vec::new()), &dir.join("out")).unwrap()
}

fn prefab_filter(dir: &Path, plan: &ResourcesPlan, asset: usize) -> Json {
    let file = serde_json::to_value(&plan.assets[asset]).unwrap()["plan"]
        .as_str()
        .unwrap()
        .to_owned();
    let scene: Json =
        serde_json::from_slice(&std::fs::read(dir.join("out").join(file)).unwrap()).unwrap();
    scene["objects"][0]["components"][0].clone()
}

fn mesh_assets(plan: &ResourcesPlan) -> Vec<Json> {
    plan.assets
        .iter()
        .map(|asset| serde_json::to_value(asset).unwrap())
        .filter(|asset| asset["type"] == "Mesh" || asset["type"] == "UnplannedMesh")
        .collect()
}

#[test]
fn a_two_stream_mesh_plans_its_channels_sub_meshes_and_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let plan = plan_prefabs(dir.path(), mesh_bytes(&two_sub_meshes()));
    let [mesh] = &mesh_assets(&plan)[..] else {
        panic!("one mesh: {:?}", plan.assets)
    };
    let triangles = |first: u32| {
        json!({"first_index": first, "index_count": 3, "topology": 0, "base_vertex": 0,
               "first_vertex": 0, "vertex_count": 4})
    };
    assert_eq!(mesh["name"], "Hex");
    assert_eq!(mesh["vertex_count"], 4);
    assert_eq!(mesh["index_format"], 0);
    assert_eq!(mesh["index_count"], 6);
    assert_eq!(
        mesh["channels"],
        json!([
            {"name": "position", "dimension": 3},
            {"name": "normal", "dimension": 3},
            {"name": "color", "dimension": 4},
            {"name": "uv0", "dimension": 2}
        ])
    );
    assert_eq!(mesh["sub_meshes"], json!([triangles(0), triangles(3)]));
    assert_eq!(
        mesh["bounds"],
        json!({"center": [0.5, 0.5, 0.0], "extent": [0.5, 0.5, 0.0]})
    );
}

#[test]
fn the_resource_holds_each_attribute_as_floats_then_32_bit_indices() {
    let dir = tempfile::tempdir().unwrap();
    let plan = plan_prefabs(dir.path(), mesh_bytes(&two_sub_meshes()));
    let mesh = &mesh_assets(&plan)[0];
    let bytes = std::fs::read(
        dir.path()
            .join("out")
            .join(mesh["resource"].as_str().unwrap()),
    )
    .unwrap();
    assert_eq!(bytes, two_stream_payload());
}

fn two_stream_payload() -> Vec<u8> {
    let mut expected = f32s(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0]);
    expected.extend(f32s(&[
        0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0,
    ]));
    expected.extend(f32s(&[1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]));
    expected.extend(f32s(&[0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0]));
    expected.extend(f32s(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0]));
    expected.extend(u32s(&[0, 1, 2, 2, 1, 3]));
    expected
}

#[test]
fn two_filters_refer_to_one_planned_mesh() {
    let dir = tempfile::tempdir().unwrap();
    let plan = plan_prefabs(dir.path(), mesh_bytes(&two_sub_meshes()));
    assert_eq!(mesh_assets(&plan).len(), 1);
    let mesh_index = plan
        .assets
        .iter()
        .position(|a| serde_json::to_value(a).unwrap()["type"] == "Mesh")
        .unwrap();
    for prefab in [0, 1] {
        let filter = prefab_filter(dir.path(), &plan, prefab);
        assert_eq!(filter["type"], "MeshFilter");
        assert_eq!(filter["mesh"], json!(mesh_index));
    }
    assert_eq!(plan.differences, Vec::<String>::new());
}

#[test]
fn a_streamed_mesh_reads_its_vertices_from_the_res_s_file() {
    let dir = tempfile::tempdir().unwrap();
    let vertices = two_stream_vertices();
    let mut file = vec![0xEE; 16];
    file.extend(&vertices);
    std::fs::write(dir.path().join("resources.assets.resS"), file).unwrap();
    let mut spec = two_sub_meshes();
    spec.vertex_data = Vec::new();
    spec.stream = (
        16,
        u32::try_from(vertices.len()).unwrap(),
        "archive:/CAB-1/resources.assets.resS",
    );
    let plan = plan_prefabs(dir.path(), mesh_bytes(&spec));
    let inline = tempfile::tempdir().unwrap();
    let reference = plan_prefabs(inline.path(), mesh_bytes(&two_sub_meshes()));
    let read = |root: &Path, plan: &ResourcesPlan| {
        let mesh = &mesh_assets(plan)[0];
        std::fs::read(root.join("out").join(mesh["resource"].as_str().unwrap())).unwrap()
    };
    assert_eq!(read(dir.path(), &plan), read(inline.path(), &reference));
    assert_eq!(mesh_assets(&plan)[0]["vertex_count"], 4);
}

#[test]
fn a_compressed_mesh_is_left_out_and_listed() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = two_sub_meshes();
    spec.compression = 2;
    let plan = plan_prefabs(dir.path(), mesh_bytes(&spec));
    assert_eq!(mesh_assets(&plan), Vec::<Json>::new());
    assert_eq!(prefab_filter(dir.path(), &plan, 0)["mesh"], Json::Null);
    let listed = plan.differences.join("\n");
    assert!(
        listed.contains("resource mesh Hex: compressed meshes are not decoded yet"),
        "{listed}"
    );
    assert!(
        listed.contains("prefab Rock: Rock: MeshFilter mesh references object 10"),
        "{listed}"
    );
}

#[test]
fn an_unsupported_vertex_format_is_left_out_and_listed() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = two_sub_meshes();
    spec.channels[0] = [0, 0, 12, 3];
    let plan = plan_prefabs(dir.path(), mesh_bytes(&spec));
    assert_eq!(mesh_assets(&plan), Vec::<Json>::new());
    let listed = plan.differences.join("\n");
    assert!(
        listed.contains(
            "resource mesh Hex: vertex channel position has format 12, which is not decoded"
        ),
        "{listed}"
    );
}

/// Three vertices: stream 0 holds 32-bit float positions (stride 12) and ends at byte 36, so
/// stream 1 starts at the next 16-byte boundary, byte 48, with three-component 8-bit colors.
fn padded_stream_mesh() -> MeshSpec {
    let mut vertex_data = f32s(&[0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0]);
    vertex_data.extend([0xAA; 12]);
    vertex_data.extend([255, 0, 0, 0, 255, 0, 0, 0, 255]);
    let mut channels = vec![[0, 0, 0, 0]; 14];
    channels[0] = [0, 0, 0, 3];
    channels[3] = [1, 0, 2, 3];
    MeshSpec {
        name: "Padded",
        sub_meshes: vec![[0, 3, 0, 0, 0, 3]],
        compression: 0,
        index_format: 0,
        indices: [0u16, 1, 2].iter().flat_map(|i| i.to_le_bytes()).collect(),
        vertex_count: 3,
        channels,
        vertex_data,
        stream: (0, 0, ""),
        skin: SkinSpec::default(),
    }
}

#[test]
fn a_later_stream_starts_on_a_16_byte_boundary_and_color_alpha_defaults_to_one() {
    let dir = tempfile::tempdir().unwrap();
    let plan = plan_prefabs(dir.path(), mesh_bytes(&padded_stream_mesh()));
    let mesh = &mesh_assets(&plan)[0];
    let bytes = std::fs::read(
        dir.path()
            .join("out")
            .join(mesh["resource"].as_str().unwrap()),
    )
    .unwrap();
    let mut expected = f32s(&[0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0]);
    expected.extend(f32s(&[
        1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0,
    ]));
    expected.extend(u32s(&[0, 1, 2]));
    assert_eq!(bytes, expected);
}

const DEFAULT_RESOURCES: &str = "Library/unity default resources";

/// One prefab per id, each with a filter that names that object of the built-in default
/// resources, which no data file holds.
fn plan_built_in(dir: &Path, ids: &[i64]) -> ResourcesPlan {
    let meshes: Vec<_> = ids.iter().map(|&id| ptr(1, id)).collect();
    plan_filter_catalog(dir, &meshes, Vec::new())
}

fn plan_filter_catalog(dir: &Path, meshes: &[PPtr], mut objects: Vec<ObjectData>) -> ResourcesPlan {
    let names: Vec<String> = (0..meshes.len()).map(|k| format!("prefabs/p{k}")).collect();
    let listed: Vec<(&str, i64)> = (0..meshes.len())
        .map(|k| (names[k].as_str(), 10 + 3 * i64::try_from(k).unwrap()))
        .collect();
    for (k, &mesh) in meshes.iter().enumerate() {
        let base = 10 + 3 * i64::try_from(k).unwrap();
        objects.push(object(
            &TYPES,
            base,
            ClassId::GAME_OBJECT,
            game_object("Prop", &[ptr(0, base + 1), ptr(0, base + 2)]),
        ));
        objects.push(object(
            &TYPES,
            base + 1,
            ClassId::TRANSFORM,
            transform(base, ptr(0, 0)),
        ));
        objects.push(object(
            &TYPES,
            base + 2,
            ClassId::MESH_FILTER,
            filter_bytes(base, mesh),
        ));
    }
    write_file(
        dir,
        "globalgamemanagers",
        &TYPES,
        None,
        vec![object(
            &TYPES,
            1,
            ClassId::RESOURCE_MANAGER,
            resource_manager(&listed),
        )],
        &["resources.assets"],
    );
    write_file(
        dir,
        "resources.assets",
        &TYPES,
        None,
        objects,
        &[DEFAULT_RESOURCES],
    );
    plan_player_resources(dir, &ScriptLayouts::new(Vec::new()), &dir.join("out")).unwrap()
}

/// The built-in shapes a plan names, in asset order.
fn shapes(plan: &ResourcesPlan) -> Vec<Json> {
    plan.assets
        .iter()
        .map(|asset| serde_json::to_value(asset).unwrap())
        .filter(|asset| asset["type"] == "PrimitiveMesh")
        .collect()
}

#[test]
fn a_built_in_mesh_plans_as_its_shape_without_geometry() {
    for (id, shape) in [
        (10202, "Cube"),
        (10207, "Sphere"),
        (10209, "Plane"),
        (10210, "Quad"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let plan = plan_built_in(dir.path(), &[id]);
        assert_eq!(
            shapes(&plan),
            [json!({"type": "PrimitiveMesh", "shape": shape})]
        );
        assert_eq!(mesh_assets(&plan), Vec::<Json>::new());
        assert_eq!(plan.differences, Vec::<String>::new());
    }
}

#[test]
fn filters_naming_one_built_in_mesh_share_it_and_nothing_is_listed() {
    let dir = tempfile::tempdir().unwrap();
    let plan = plan_built_in(dir.path(), &[10210, 10210, 10209]);
    assert_eq!(shapes(&plan).len(), 2, "{:?}", plan.assets);
    let index_of = |shape: &str| {
        plan.assets
            .iter()
            .position(|a| serde_json::to_value(a).unwrap()["shape"] == shape)
            .unwrap()
    };
    assert_eq!(
        prefab_filter(dir.path(), &plan, 0)["mesh"],
        json!(index_of("Quad"))
    );
    assert_eq!(
        prefab_filter(dir.path(), &plan, 1)["mesh"],
        json!(index_of("Quad"))
    );
    assert_eq!(
        prefab_filter(dir.path(), &plan, 2)["mesh"],
        json!(index_of("Plane"))
    );
    assert_eq!(plan.differences, Vec::<String>::new());
    assert!(matches!(
        &plan.assets[index_of("Quad")],
        ResourceAsset::PrimitiveMesh {
            shape: PrimitiveShape::Quad
        }
    ));
    assert_mixed_catalog();
}

fn assert_mixed_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let quad = ptr(1, 10210);
    let hex = ptr(0, 100);
    let mesh = object(&TYPES, 100, ClassId::MESH, mesh_bytes(&two_sub_meshes()));
    let plan = plan_filter_catalog(dir.path(), &[quad, hex, quad, hex], vec![mesh]);
    assert_eq!(
        shapes(&plan),
        [json!({"type": "PrimitiveMesh", "shape": "Quad"})]
    );
    assert_eq!(plan.differences, Vec::<String>::new());
    assert_eq!(plan.entries.len(), 4);
    assert_eq!(plan.assets.len(), 6);
    let index_of = |kind: &str| {
        plan.assets
            .iter()
            .position(|a| serde_json::to_value(a).unwrap()["type"] == kind)
            .unwrap()
    };
    let primitive = index_of("PrimitiveMesh");
    let ordinary = index_of("Mesh");
    assert!(primitive < ordinary);
    for (slot, expected) in [primitive, ordinary, primitive, ordinary]
        .into_iter()
        .enumerate()
    {
        let entry = &plan.entries[slot];
        assert_eq!(entry.path, format!("prefabs/p{slot}"));
        let filter = prefab_filter(dir.path(), &plan, entry.asset.unwrap());
        assert_eq!(filter["type"], "MeshFilter");
        assert_eq!(filter["mesh"], json!(expected));
    }
    let mesh = serde_json::to_value(&plan.assets[ordinary]).unwrap();
    assert_eq!(mesh["name"], "Hex");
    let file = format!("{ordinary}.bin");
    assert_eq!(mesh["resource"], format!("resources/{file}"));
    let resources = dir.path().join("out/resources");
    let mut files = std::fs::read_dir(&resources).unwrap();
    assert_eq!(files.next().unwrap().unwrap().path(), resources.join(&file));
    assert!(files.next().is_none());
    let bytes = std::fs::read(resources.join(file)).unwrap();
    assert_eq!(bytes.len(), 216);
    assert_eq!(bytes, two_stream_payload());
}

fn write_named_mesh_catalog(dir: &Path) {
    let mut manager = ObjectWriter::new(false);
    manager.i32(4);
    manager
        .string("named/quad")
        .unwrap()
        .pptr(ptr(1, 10210))
        .string("named/quad-alias")
        .unwrap()
        .pptr(ptr(1, 10210))
        .string("prefabs/quad-user")
        .unwrap()
        .pptr(ptr(2, 10))
        .string("named/plane")
        .unwrap()
        .pptr(ptr(1, 10209));
    manager.i32(0);
    let managers = manager.finish();
    write_file(
        dir,
        "globalgamemanagers",
        &TYPES,
        None,
        vec![object(&TYPES, 1, ClassId::RESOURCE_MANAGER, managers)],
        &[DEFAULT_RESOURCES, "resources.assets"],
    );
    write_file(
        dir,
        "resources.assets",
        &TYPES,
        None,
        vec![
            object(
                &TYPES,
                10,
                ClassId::GAME_OBJECT,
                game_object("Quad user", &[ptr(0, 11), ptr(0, 12)]),
            ),
            object(&TYPES, 11, ClassId::TRANSFORM, transform(10, ptr(0, 0))),
            object(
                &TYPES,
                12,
                ClassId::MESH_FILTER,
                filter_bytes(10, ptr(2, 10210)),
            ),
        ],
        &["unused.assets", DEFAULT_RESOURCES],
    );
}

#[test]
fn named_built_in_meshes_share_assets_with_prefab_references() {
    let dir = tempfile::tempdir().unwrap();
    write_named_mesh_catalog(dir.path());
    let plan = plan_player_resources(
        dir.path(),
        &ScriptLayouts::new(Vec::new()),
        &dir.path().join("out"),
    )
    .unwrap();
    assert_eq!(
        plan.entries
            .iter()
            .map(|entry| (entry.path.as_str(), entry.class.as_str(), entry.asset))
            .collect::<Vec<_>>(),
        [
            ("named/quad", "Mesh", Some(0)),
            ("named/quad-alias", "Mesh", Some(0)),
            ("prefabs/quad-user", "GameObject", Some(1)),
            ("named/plane", "Mesh", Some(2)),
        ]
    );
    assert_eq!(
        shapes(&plan),
        [
            json!({"type": "PrimitiveMesh", "shape": "Quad"}),
            json!({"type": "PrimitiveMesh", "shape": "Plane"}),
        ]
    );
    assert!(mesh_assets(&plan).is_empty());
    assert_eq!(plan.assets.len(), 3);
    let filter = prefab_filter(dir.path(), &plan, 1);
    assert_eq!(filter["type"], "MeshFilter");
    assert_eq!(filter["mesh"], json!(0));
    assert_eq!(plan.differences, Vec::<String>::new());
    assert!(!dir.path().join("out/resources").exists());
}

#[test]
fn a_built_in_mesh_the_engine_does_not_generate_stays_null_and_is_listed() {
    let dir = tempfile::tempdir().unwrap();
    let plan = plan_built_in(dir.path(), &[10299]);
    assert_eq!(mesh_assets(&plan), Vec::<Json>::new());
    assert_eq!(shapes(&plan), Vec::<Json>::new());
    let filter = prefab_filter(dir.path(), &plan, 0);
    assert_eq!(filter["type"], "MeshFilter");
    assert_eq!(filter.get("mesh"), Some(&Json::Null));
    let listed = plan.differences.join("\n");
    assert!(
        listed.contains(
            "MeshFilter mesh references object 10299 of file 1, which the plan does not hold"
        ),
        "{listed}"
    );
}

#[test]
fn an_object_of_another_external_file_with_a_primitive_id_is_not_a_primitive() {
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
            resource_manager(&[("prefabs/p0", 10)]),
        )],
        &["resources.assets"],
    );
    write_file(
        dir.path(),
        "resources.assets",
        &TYPES,
        None,
        vec![
            object(
                &TYPES,
                10,
                ClassId::GAME_OBJECT,
                game_object("Prop", &[ptr(0, 11), ptr(0, 12)]),
            ),
            object(&TYPES, 11, ClassId::TRANSFORM, transform(10, ptr(0, 0))),
            object(
                &TYPES,
                12,
                ClassId::MESH_FILTER,
                filter_bytes(10, ptr(1, 10210)),
            ),
        ],
        &["other.assets"],
    );
    let plan = plan_player_resources(
        dir.path(),
        &ScriptLayouts::new(Vec::new()),
        &dir.path().join("out"),
    )
    .unwrap();
    assert_eq!(mesh_assets(&plan), Vec::<Json>::new());
    assert_eq!(shapes(&plan), Vec::<Json>::new());
    let filter = prefab_filter(dir.path(), &plan, 0);
    assert_eq!(filter["type"], "MeshFilter");
    assert_eq!(filter.get("mesh"), Some(&Json::Null));
}
