//! Skinned renderers of prefabs that name no bones: the importer adds the skeleton of their
//! animator's avatar to the prefab as objects and names the bones the mesh lists.

#[path = "support/player_file.rs"]
mod player_file;
use player_file::{object, ptr, write_file};
use std::path::Path;

use serde_json::{Value as Json, json};
use worldrunner_unity_import::player_resources::{ResourcesPlan, plan_player_resources};
use worldrunner_unity_serialized::{
    ClassId,
    object::PPtr,
    script_data::ScriptLayouts,
    write::{ObjectData, ObjectWriter},
};

#[path = "support/avatar_bytes.rs"]
mod avatar_bytes;
#[path = "support/mesh_bytes.rs"]
mod mesh_bytes;
#[path = "support/renderer_bytes.rs"]
mod renderer_bytes;
use avatar_bytes::{AvatarSpec, NodeSpec, at, avatar_bytes, hips_and_spine, id};
use mesh_bytes::{MeshSpec, SkinSpec, mesh_bytes};
use renderer_bytes::{
    Rig, Settings, distinct, filter_bytes, game_object, mesh_renderer_bytes, skinned_bytes,
    transform as transform_bytes,
};

const TYPES: [ClassId; 9] = [
    ClassId::GAME_OBJECT,
    ClassId::TRANSFORM,
    ClassId::SKINNED_MESH_RENDERER,
    ClassId::RESOURCE_MANAGER,
    ClassId::MESH,
    ClassId::ANIMATOR,
    ClassId::AVATAR,
    ClassId::MESH_FILTER,
    ClassId::MESH_RENDERER,
];

fn animator_bytes(owner: i64, avatar: PPtr) -> Vec<u8> {
    let mut w = ObjectWriter::new(false);
    w.pptr(ptr(0, owner)).u8(1).align();
    w.pptr(avatar).pptr(ptr(0, 0));
    w.i32(0).i32(0).bytes(&[0; 8]);
    w.finish()
}

/// A mesh of one triangle that blends bones 0 and 1, whose skin lists `hashes` with the first
/// as its root.
fn skinned_mesh(hashes: [u32; 2]) -> MeshSpec {
    let mut vertex_data = Vec::new();
    for position in [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        vertex_data.extend(position.iter().flat_map(|v| v.to_le_bytes()));
        vertex_data.extend(
            [1.0_f32, 0.0, 0.0, 0.0]
                .iter()
                .flat_map(|v| v.to_le_bytes()),
        );
        vertex_data.extend([0_u32, 1, 0, 0].iter().flat_map(|v| v.to_le_bytes()));
    }
    let mut channels = vec![[0, 0, 0, 0]; 14];
    channels[0] = [0, 0, 0, 3];
    channels[12] = [0, 12, 0, 4];
    channels[13] = [0, 28, 10, 4];
    let identity = std::array::from_fn(|i| if i % 5 == 0 { 1.0 } else { 0.0 });
    MeshSpec {
        name: "Body",
        sub_meshes: vec![[0, 3, 0, 0, 0, 3]],
        compression: 0,
        index_format: 0,
        indices: [0u16, 1, 2].iter().flat_map(|i| i.to_le_bytes()).collect(),
        vertex_count: 3,
        channels,
        vertex_data,
        stream: (0, 0, ""),
        skin: SkinSpec {
            bind_poses: vec![identity, identity],
            bone_hashes: hashes.to_vec(),
            root_hash: hashes[0],
            variable_weights: Vec::new(),
        },
    }
}

/// What one prefab of a test holds: the avatar, how many `Body` renderers it has under the
/// animator's object `Rig` and the bones each names.
struct Prefab {
    avatar: Option<AvatarSpec>,
    hashes: [u32; 2],
    mesh_id: i64,
    renderers: usize,
    bones: [Option<i64>; 2],
}

impl Prefab {
    fn hips_and_spine() -> Self {
        Self {
            avatar: Some(hips_and_spine()),
            hashes: [id("Hips"), id("Hips/Spine")],
            mesh_id: 10,
            renderers: 1,
            bones: [None; 2],
        }
    }
}

/// Object 2 is `Rig`, which draws the mesh with a filter and a renderer and has the animator 7 when
/// the prefab has an avatar. Its children are `Body`, `Body2` and so on: the game object 20 + 10 n,
/// its transform 21 + 10 n and its skinned renderer 22 + 10 n. Their bones are the transforms
/// `prefab.bones` give.
fn objects(prefab: &Prefab) -> Vec<ObjectData> {
    let enabled = Settings {
        enabled: true,
        ..distinct()
    };
    let children: Vec<PPtr> = (0..prefab.renderers)
        .map(|n| ptr(0, 21 + 10 * i64::try_from(n).unwrap()))
        .collect();
    let mut components = vec![ptr(0, 3), ptr(0, 11), ptr(0, 12)];
    components.extend(prefab.avatar.as_ref().map(|_| ptr(0, 7)));
    let mut objects = vec![
        object(
            &TYPES,
            2,
            ClassId::GAME_OBJECT,
            game_object("Rig", &components),
        ),
        object(
            &TYPES,
            3,
            ClassId::TRANSFORM,
            transform_bytes(2, ptr(0, 0), &children),
        ),
        object(
            &TYPES,
            prefab.mesh_id,
            ClassId::MESH,
            mesh_bytes(&skinned_mesh(prefab.hashes)),
        ),
        object(
            &TYPES,
            11,
            ClassId::MESH_FILTER,
            filter_bytes(2, ptr(0, prefab.mesh_id)),
        ),
        object(
            &TYPES,
            12,
            ClassId::MESH_RENDERER,
            mesh_renderer_bytes(2, &enabled, &[]),
        ),
    ];
    if let Some(avatar) = &prefab.avatar {
        objects.push(object(
            &TYPES,
            7,
            ClassId::ANIMATOR,
            animator_bytes(2, ptr(0, 9)),
        ));
        objects.push(object(&TYPES, 9, ClassId::AVATAR, avatar_bytes(avatar)));
    }
    objects.extend(renderer_objects(prefab, &enabled));

    objects
}

fn renderer_objects(prefab: &Prefab, enabled: &Settings) -> Vec<ObjectData> {
    let mut objects = Vec::new();
    let bones: Vec<PPtr> = prefab.bones.iter().flatten().map(|&b| ptr(0, b)).collect();
    for n in 0..prefab.renderers {
        let base = 20 + 10 * i64::try_from(n).unwrap();
        let name = if n == 0 {
            "Body".to_owned()
        } else {
            format!("Body{}", n + 1)
        };
        let rig = Rig {
            bones: &bones,
            root_bone: bones.first().copied().unwrap_or(ptr(0, 0)),
        };
        objects.push(object(
            &TYPES,
            base,
            ClassId::GAME_OBJECT,
            game_object(&name, &[ptr(0, base + 1), ptr(0, base + 2)]),
        ));
        objects.push(object(
            &TYPES,
            base + 1,
            ClassId::TRANSFORM,
            transform_bytes(base, ptr(0, 3), &[]),
        ));
        objects.push(object(
            &TYPES,
            base + 2,
            ClassId::SKINNED_MESH_RENDERER,
            skinned_bytes(base, enabled, ptr(0, prefab.mesh_id), &[], &rig),
        ));
    }
    objects
}

fn plan_prefab(dir: &Path, prefab: &Prefab) -> ResourcesPlan {
    let mut managers = ObjectWriter::new(false);
    managers
        .i32(1)
        .string("prefabs/rig")
        .unwrap()
        .pptr(ptr(1, 2));
    managers.i32(0);
    write_file(
        dir,
        "globalgamemanagers",
        &TYPES,
        None,
        vec![object(
            &TYPES,
            1,
            ClassId::RESOURCE_MANAGER,
            managers.finish(),
        )],
        &["resources.assets"],
    );
    write_file(dir, "resources.assets", &TYPES, None, objects(prefab), &[]);
    plan_player_resources(dir, &ScriptLayouts::new(Vec::new()), &dir.join("out")).unwrap()
}

/// The objects of the planned prefab as JSON.
fn planned_objects(dir: &Path, plan: &ResourcesPlan) -> Vec<Json> {
    let file = plan
        .assets
        .iter()
        .find_map(|asset| match serde_json::to_value(asset).unwrap() {
            Json::Object(fields) if fields["type"] == "Prefab" => {
                Some(fields["plan"].as_str().unwrap().to_owned())
            }
            _ => None,
        })
        .expect("a prefab is planned");
    let scene: Json =
        serde_json::from_slice(&std::fs::read(dir.join("out").join(file)).unwrap()).unwrap();
    scene["objects"].as_array().unwrap().clone()
}

fn names(objects: &[Json]) -> Vec<&str> {
    objects
        .iter()
        .map(|o| o["name"].as_str().unwrap())
        .collect()
}

fn skinned(object: &Json) -> &Json {
    &object["components"][0]
}

#[test]
fn a_renderer_with_no_bones_gets_the_skeleton_of_its_animators_avatar() {
    let dir = tempfile::tempdir().unwrap();
    let plan = plan_prefab(dir.path(), &Prefab::hips_and_spine());
    let objects = planned_objects(dir.path(), &plan);
    assert_eq!(names(&objects), ["Rig", "Body", "Hips", "Spine"]);
    assert_eq!(objects[2]["parent"], json!(0));
    assert_eq!(objects[3]["parent"], json!(2));
    assert_eq!(objects[2]["position"], json!([0.0, 1.0, 0.0]));
    assert_eq!(objects[3]["position"], json!([0.0, 0.5, 0.0]));
    assert_eq!(objects[3]["rotation"], json!([0.5, 0.5, 0.5, 0.5]));
    assert_eq!(objects[3]["scale"], json!([2.0, 2.0, 2.0]));
    assert_eq!(objects[2]["template"], json!(true));
    assert_eq!(objects[2]["components"], json!([]));
    assert_eq!(skinned(&objects[1])["bones"], json!([2, 3]));
    assert_eq!(skinned(&objects[1])["root_bone"], json!(2));
    assert_eq!(plan.differences, Vec::<String>::new());
}

#[test]
fn ordinary_mesh_id_10210_keeps_avatar_bone_resolution_and_uses_its_mesh_asset_index() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefab = Prefab::hips_and_spine();
    prefab.mesh_id = 10210;
    let plan = plan_prefab(dir.path(), &prefab);
    let objects = planned_objects(dir.path(), &plan);
    let assets: Vec<Json> = plan
        .assets
        .iter()
        .map(|asset| serde_json::to_value(asset).unwrap())
        .collect();
    let mesh_index = assets
        .iter()
        .position(|asset| asset["type"] == "Mesh" && asset["name"] == "Body")
        .expect("the ordinary resources.assets mesh is planned");
    assert_eq!(plan.entries.len(), 1);
    let prefab_index = plan.entries[0].asset.unwrap();
    assert_eq!(assets[prefab_index]["type"], "Prefab");
    assert_eq!(plan.differences, Vec::<String>::new());
    assert_eq!(names(&objects), ["Rig", "Body", "Hips", "Spine"]);
    let filter = &objects[0]["components"][0];
    assert_eq!(filter["type"], "MeshFilter");
    assert_eq!(filter["mesh"], json!(mesh_index));
    assert_eq!(skinned(&objects[1])["type"], "SkinnedMeshRenderer");
    assert_eq!(skinned(&objects[1])["mesh"], json!(mesh_index));
    assert_eq!(skinned(&objects[1])["bones"], json!([2, 3]));
    assert_eq!(skinned(&objects[1])["root_bone"], json!(2));
}

#[test]
fn the_root_bone_is_the_node_of_the_meshs_root_hash_wherever_it_sits_in_the_bone_list() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefab = Prefab::hips_and_spine();
    prefab.hashes = [id("Hips/Spine"), id("Hips")];
    let plan = plan_prefab(dir.path(), &prefab);
    let objects = planned_objects(dir.path(), &plan);
    assert_eq!(skinned(&objects[1])["bones"], json!([3, 2]));
    assert_eq!(skinned(&objects[1])["root_bone"], json!(3));
}

#[test]
fn an_avatar_node_that_names_an_existing_child_reuses_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefab = Prefab::hips_and_spine();
    prefab.avatar = Some(AvatarSpec {
        nodes: vec![
            NodeSpec {
                path: "",
                parent: -1,
                pose: at([0.0; 3]),
            },
            NodeSpec {
                path: "Body",
                parent: 0,
                pose: at([9.0; 3]),
            },
            NodeSpec {
                path: "Hips",
                parent: 0,
                pose: at([0.0, 1.0, 0.0]),
            },
        ],
        ..hips_and_spine()
    });
    prefab.hashes = [id("Hips"), id("Body")];
    let plan = plan_prefab(dir.path(), &prefab);
    let objects = planned_objects(dir.path(), &plan);
    assert_eq!(names(&objects), ["Rig", "Body", "Hips"]);
    assert_eq!(objects[1]["position"], json!([0.0, 0.0, 0.0]));
    assert_eq!(skinned(&objects[1])["bones"], json!([2, 1]));
    assert_eq!(skinned(&objects[1])["root_bone"], json!(2));
}

#[test]
fn a_bone_hash_the_avatar_lacks_leaves_its_slot_empty_and_is_listed() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefab = Prefab::hips_and_spine();
    prefab.hashes = [id("Hips"), id("Tail")];
    let plan = plan_prefab(dir.path(), &prefab);
    let objects = planned_objects(dir.path(), &plan);
    assert_eq!(skinned(&objects[1])["bones"], json!([2, null]));
    assert_eq!(skinned(&objects[1])["root_bone"], json!(2));
    let listed = plan.differences.join("\n");
    assert!(
        listed.contains("Body: SkinnedMeshRenderer bone 1 is not a node of the animator's avatar"),
        "{listed}"
    );
}

#[test]
fn a_renderer_that_has_bones_adds_no_objects() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefab = Prefab::hips_and_spine();
    prefab.bones = [Some(3), Some(21)];
    let plan = plan_prefab(dir.path(), &prefab);
    let objects = planned_objects(dir.path(), &plan);
    assert_eq!(names(&objects), ["Rig", "Body"]);
    assert_eq!(skinned(&objects[1])["bones"], json!([0, 1]));
    assert_eq!(skinned(&objects[1])["root_bone"], json!(0));
}

#[test]
fn renderers_under_one_animator_share_one_skeleton() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefab = Prefab::hips_and_spine();
    prefab.renderers = 2;
    let plan = plan_prefab(dir.path(), &prefab);
    let objects = planned_objects(dir.path(), &plan);
    assert_eq!(names(&objects), ["Rig", "Body", "Body2", "Hips", "Spine"]);
    for renderer in [1, 2] {
        assert_eq!(skinned(&objects[renderer])["bones"], json!([3, 4]));
        assert_eq!(skinned(&objects[renderer])["root_bone"], json!(3));
    }
}

#[test]
fn a_renderer_with_no_animator_keeps_no_bones_and_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefab = Prefab::hips_and_spine();
    prefab.avatar = None;
    let plan = plan_prefab(dir.path(), &prefab);
    let objects = planned_objects(dir.path(), &plan);
    assert_eq!(names(&objects), ["Rig", "Body"]);
    assert_eq!(skinned(&objects[1])["bones"], json!([]));
    assert_eq!(skinned(&objects[1])["root_bone"], Json::Null);
    let listed = plan.differences.join("\n");
    assert!(
        listed.contains(
            "Body: SkinnedMeshRenderer has no bones and no animator avatar to take them from"
        ),
        "{listed}"
    );
}

#[test]
fn an_avatar_that_does_not_decode_leaves_the_renderer_as_it_was_and_is_listed() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefab = Prefab::hips_and_spine();
    prefab.avatar = Some(AvatarSpec {
        axes: 2,
        ..hips_and_spine()
    });
    let plan = plan_prefab(dir.path(), &prefab);
    let objects = planned_objects(dir.path(), &plan);
    assert_eq!(names(&objects), ["Rig", "Body"]);
    assert_eq!(skinned(&objects[1])["bones"], json!([]));
    let listed = plan.differences.join("\n");
    assert!(
        listed.contains("Body: SkinnedMeshRenderer avatar of Rig does not decode")
            && listed.contains("humanoid"),
        "{listed}"
    );
}
