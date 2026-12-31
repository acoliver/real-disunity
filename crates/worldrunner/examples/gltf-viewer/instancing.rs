use super::{
    tests::{engine_options, extend_fixture},
    *,
};
use serde_json::{Value, json};
use worldrunner::gltf::load_glb;

fn placements(edit: impl FnOnce(&mut Value)) -> GltfAssetParts {
    let bytes = extend_fixture(&[], |doc| {
        doc["extensionsUsed"] = json!(["EXT_mesh_gpu_instancing"]);
        // The triangle's positions double as translations: origin, +X and +Y.
        doc["nodes"][2]["extensions"] = json!({
            "EXT_mesh_gpu_instancing": {"attributes": {"TRANSLATION": 0}}
        });
        edit(doc);
    });
    load_glb(&bytes, engine_options()).unwrap().into_parts()
}

#[test]
fn default_scene_frames_all_placements_and_converts_the_mesh_once() {
    let (scene, view) = prepare(placements(|_| {})).unwrap();
    let objects = scene.geometry().objects();
    assert_eq!(objects.len(), 3);
    assert_eq!(scene.geometry().meshes().len(), 1);
    let positions = objects
        .iter()
        .map(|o| o.transform().position_millimeters)
        .collect::<Vec<_>>();
    assert_eq!(positions, [[2000, 0, 0], [3000, 0, 0], [2000, 0, 1000]]);
    assert!(
        objects
            .iter()
            .all(|o| o.mesh() == objects[0].mesh() && o.material() == objects[0].material())
    );
    let expected = frame(DVec3::new(2.0, 0.0, 0.0), DVec3::new(4.0, 0.0, 2.0)).unwrap();
    assert_eq!(view, expected);
}

#[test]
fn first_scene_fallback_excludes_instances_from_other_scenes() {
    let parts = placements(|doc| {
        doc.as_object_mut().unwrap().remove("scene");
    });
    let (scene, _) = prepare(parts).unwrap();
    let objects = scene.geometry().objects();
    assert_eq!(objects.len(), 1);
    assert_eq!(objects[0].transform().position_millimeters, [4000, 0, 0]);
}

#[test]
fn no_scenes_places_orphans_and_instances_in_file_order() {
    let parts = placements(|doc| {
        let root = doc.as_object_mut().unwrap();
        root.remove("scene");
        root.remove("scenes");
    });
    let xs = scene_placements(&parts)
        .unwrap()
        .into_iter()
        .map(|(_, m)| m.w_axis.x)
        .collect::<Vec<_>>();
    assert_eq!(xs, [4000., 2000., 3000., 2000., 8000.]);
}

#[test]
fn viewer_charges_each_primitive_for_each_instance() {
    let count = MAX_PLACEMENTS / 2 + 1;
    let bytes = extend_fixture(&vec![0; count * 12], |doc| {
        doc["extensionsUsed"] = json!(["EXT_mesh_gpu_instancing"]);
        doc["nodes"][2]["extensions"] = json!({
            "EXT_mesh_gpu_instancing": {"attributes": {"TRANSLATION": 1}}
        });
        doc["buffers"][0]["byteLength"] = json!(36 + count * 12);
        doc["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer": 0, "byteOffset": 36, "byteLength": count * 12
        }));
        doc["accessors"].as_array_mut().unwrap().push(json!({
            "bufferView": 1, "componentType": 5126, "count": count, "type": "VEC3"
        }));
        let primitives = doc["meshes"][0]["primitives"].as_array_mut().unwrap();
        primitives.push(primitives[0].clone());
    });
    let asset = load_glb(&bytes, engine_options()).unwrap();
    let Err(error) = prepare(asset.into_parts()) else {
        panic!("accepted 100002 primitive placements")
    };
    assert_eq!(
        error.to_string(),
        "GLB exceeds viewer limit of 100000 primitive placements"
    );
}
