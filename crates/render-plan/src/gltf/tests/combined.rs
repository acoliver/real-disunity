use serde_json::json;

use super::{hardening::edit_glb, *};

#[test]
fn sparse_mesh_and_placements_share_a_stream_without_moving_lights_or_cameras() {
    let bytes = edit_glb(&triangle_glb(), |doc, bin| {
        let names = [
            "KHR_lights_punctual",
            "KHR_materials_variants",
            "EXT_mesh_gpu_instancing",
        ];
        doc["extensionsUsed"] = json!(names);
        doc["extensionsRequired"] = json!(names);
        doc["extensions"][names[0]]["lights"] = json!([{"type":"point"}]);
        doc["extensions"][names[1]]["variants"] = json!([{"name":"night"}]);
        doc["materials"] = json!([{"name":"dark"}]);
        doc["cameras"] = json!([{"type":"perspective", "perspective":{"yfov":0.75,"znear":1}}]);
        let node = &mut doc["nodes"][0];
        node["camera"] = json!(0);
        node["extensions"][names[0]] = json!({"light":0});
        node["extensions"][names[2]] = json!({"attributes":{"TRANSLATION":0}});
        let primitive = &mut doc["meshes"][0]["primitives"][0];
        primitive["mode"] = json!(5);
        primitive["extensions"][names[1]]["mappings"] = json!([{"material":0,"variants":[0]}]);
        // Replace +X with +2X in both the triangle strip and its placement stream.
        bin.extend([1, 0, 0, 0]);
        bin.extend([2.0_f32, 0.0, 0.0].into_iter().flat_map(f32::to_le_bytes));
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["bufferViews"].as_array_mut().unwrap().extend([
            json!({"buffer":0,"byteOffset":36,"byteLength":1}),
            json!({"buffer":0,"byteOffset":40,"byteLength":12}),
        ]);
        doc["accessors"][0]["max"] = json!([2, 1, 0]);
        doc["accessors"][0]["sparse"] = json!({"count":1,
            "indices":{"bufferView":1,"componentType":5121},"values":{"bufferView":2}});
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let (world, primitive, _) = asset.instances().nth(1).unwrap();
    assert_eq!(Vec3::from_array(primitive.positions()[1]), 2.0 * Vec3::X);
    assert_eq!(world.w_axis.truncate(), 2.0 * Vec3::X);
    assert_eq!(primitive.material_for_variant(Some(0)), Some(0));
    assert_eq!(primitive.material, None);
    let parts = asset.into_parts();
    assert_eq!(parts.scene_mesh_placements(0).unwrap().count(), 3);
    assert_eq!(parts.nodes().len(), 1);
    assert_eq!(parts.worlds(), &[Mat4::IDENTITY]);
    assert_eq!(parts.nodes()[0].camera, Some(0));
    assert_eq!(parts.nodes()[0].light, Some(0));
    assert_eq!(parts.variants(), &["night"]);
}

#[test]
fn sparse_translations_without_a_base_view_start_at_zero() {
    let bytes = edit_glb(&triangle_glb(), |doc, bin| {
        doc["extensionsUsed"] = json!(["EXT_mesh_gpu_instancing"]);
        doc["nodes"][0]["extensions"] = json!({
            "EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":1}}
        });
        bin.extend([1, 0, 0, 0]);
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer":0,"byteOffset":36,"byteLength":1
        }));
        // Use the third position (+Y) as the only replacement, at slot 1.
        doc["accessors"].as_array_mut().unwrap().push(json!({
            "componentType":5126,"type":"VEC3","count":3,
            "sparse":{"count":1,"indices":{"bufferView":1,"componentType":5121},
                "values":{"bufferView":0,"byteOffset":24}}
        }));
    });
    let parts = load_glb(&bytes, GltfOptions::default())
        .unwrap()
        .into_parts();
    let offsets = parts
        .mesh_placements()
        .map(|(_, m)| m.w_axis.truncate())
        .collect::<Vec<_>>();
    assert_eq!(offsets, [Vec3::ZERO, Vec3::Y, Vec3::ZERO]);
}
