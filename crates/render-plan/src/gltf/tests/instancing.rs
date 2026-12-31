use super::*;
use serde_json::{Value, json};

fn with_instances(edit: impl FnOnce(&mut Value, &mut Vec<u8>)) -> Vec<u8> {
    let bytes = triangle_glb();
    hardening::edit_glb(&bytes, |doc, bin| {
        let start = bin.len();
        for value in [0.0_f32, 0.0, 0.0, 2.0, 0.0, 0.0] {
            bin.extend_from_slice(&value.to_le_bytes());
        }
        let view = doc["bufferViews"].as_array().unwrap().len();
        doc["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer":0, "byteOffset":start, "byteLength":24
        }));
        let accessor = doc["accessors"].as_array().unwrap().len();
        doc["accessors"].as_array_mut().unwrap().push(json!({
            "bufferView":view, "componentType":5126, "count":2, "type":"VEC3"
        }));
        doc["nodes"][0]["extensions"] = json!({"EXT_mesh_gpu_instancing":{
            "attributes":{"TRANSLATION":accessor}
        }});
        doc["extensionsUsed"] = json!(["EXT_mesh_gpu_instancing"]);
        edit(doc, bin);
        doc["buffers"][0]["byteLength"] = json!(bin.len());
    })
}

fn assert_invalid(bytes: &[u8]) {
    let Err(error) = load_glb(bytes, GltfOptions::default()) else {
        panic!("accepted malformed mesh instances")
    };
    assert!(matches!(error, GltfError::Invalid(_)), "{error}");
}

#[test]
fn ordinary_mesh_still_has_one_placement() {
    let asset = load_glb(&triangle_glb(), GltfOptions::default()).unwrap();
    assert_eq!(asset.instances().count(), 1);
    assert_eq!(
        asset.scene_instances(0).unwrap().next().unwrap().0,
        Mat4::IDENTITY
    );
}

#[test]
fn optional_instancing_preserves_placement_order_and_original_node() {
    let bytes = with_instances(|doc, _| {
        doc["nodes"][0]["translation"] = json!([10, 0, 0]);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(asset.nodes().len(), 1);
    assert_eq!(asset.nodes()[0].mesh, Some(0));
    let placements = asset
        .instances()
        .map(|(world, _, _)| world.transform_point3(Vec3::ZERO))
        .collect::<Vec<_>>();
    assert_eq!(placements, [Vec3::new(10., 0., 0.), Vec3::new(12., 0., 0.)]);
}

#[test]
fn required_instancing_is_supported_and_reported() {
    let bytes = with_instances(|doc, _| {
        doc["extensionsRequired"] = json!(["EXT_mesh_gpu_instancing"]);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(asset.required_extensions(), ["EXT_mesh_gpu_instancing"]);
    assert_eq!(asset.instances().count(), 2);
}

#[test]
fn each_instance_repeats_every_primitive_and_material_reference() {
    let bytes = with_instances(|doc, _| {
        let primitive = doc["meshes"][0]["primitives"][0].clone();
        doc["meshes"][0]["primitives"]
            .as_array_mut()
            .unwrap()
            .push(primitive);
        doc["materials"] = json!([{"name":"shared"}]);
        doc["meshes"][0]["primitives"][0]["material"] = json!(0);
        doc["meshes"][0]["primitives"][1]["material"] = json!(0);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let repeated = asset.instances().collect::<Vec<_>>();
    assert_eq!(repeated.len(), 4);
    assert!(std::ptr::eq(repeated[0].1, repeated[2].1));
    assert!(std::ptr::eq(repeated[1].1, repeated[3].1));
    assert!(!std::ptr::eq(repeated[0].1, repeated[1].1));
    assert_eq!(repeated[2].0.w_axis.x.to_bits(), 2.0_f32.to_bits());
    assert_eq!(repeated[0].2.name.as_deref(), Some("shared"));
    assert!(std::ptr::eq(repeated[0].2, repeated[1].2));
    assert_eq!(repeated[0].0, repeated[1].0);
    assert_eq!(repeated[2].0, repeated[3].0);
}

#[test]
fn parent_world_is_composed_once_for_each_instanced_child() {
    let bytes = with_instances(|doc, _| {
        doc["nodes"] = json!([
            {"translation":[5,0,0], "scale":[3,1,1], "children":[1]},
            {"mesh":0, "translation":[0,3,0], "children":[2], "extensions":doc["nodes"][0]["extensions"].clone()},
            {"mesh":0, "translation":[1,0,0]}
        ]);
        doc["scenes"][0]["nodes"] = json!([0]);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let positions = asset
        .scene_instances(0)
        .unwrap()
        .map(|(world, _, _)| world.transform_point3(Vec3::ZERO))
        .collect::<Vec<_>>();
    assert_eq!(
        positions,
        [
            Vec3::new(5., 3., 0.),
            Vec3::new(11., 3., 0.),
            Vec3::new(8., 3., 0.)
        ]
    );
    assert_eq!(asset.nodes().len(), 3);
    let worlds = (0..3)
        .map(|i| asset.world_transform(i).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(worlds[1].w_axis.truncate(), Vec3::new(5., 3., 0.));
    assert_eq!(worlds[2].w_axis.truncate(), Vec3::new(8., 3., 0.));
    let parts = asset.into_parts();
    assert_eq!(parts.worlds(), worlds);
    assert_eq!(parts.scene_nodes(0).unwrap().collect::<Vec<_>>(), [0, 1, 2]);
}

#[test]
fn scene_traversal_selects_roots_and_all_instances_keeps_orphans() {
    let bytes = with_instances(|doc, _| {
        let extension = doc["nodes"][0]["extensions"].clone();
        doc["nodes"] = json!([
            {"mesh":0, "extensions":extension},
            {"mesh":0, "translation":[8,0,0]}
        ]);
        doc["scenes"] = json!([{"nodes":[0]}]);
        doc["scene"] = json!(0);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(asset.scene_instances(0).unwrap().count(), 2);
    assert_eq!(asset.instances().count(), 3);
}

#[test]
fn authored_and_engine_spaces_convert_instance_translations() {
    let bytes = with_instances(|_, bin| {
        bin.truncate(bin.len() - 12);
        bin.extend([2.0_f32, 3.0, 4.0].into_iter().flat_map(f32::to_le_bytes));
    });
    for (space, expected) in [
        (GltfSpace::Authored, Vec3::new(2., 3., 4.)),
        (GltfSpace::EngineScene, Vec3::new(2000., -4000., 3000.)),
    ] {
        let asset = load_glb(
            &bytes,
            GltfOptions {
                space,
                ..GltfOptions::default()
            },
        )
        .unwrap();
        assert_eq!(
            asset.instances().nth(1).unwrap().0.w_axis.truncate(),
            expected
        );
    }
}

#[test]
fn instance_trs_and_normalized_signed_rotation_accessors_are_applied() {
    let bytes = with_instances(|doc, bin| {
        let start = bin.len();
        bin.extend_from_slice(&[0, 0, 0, 127, 0, 0, 128, 0]);
        for value in [2.0_f32, 2.0, 2.0, 3.0, 3.0, 3.0] {
            bin.extend_from_slice(&value.to_le_bytes());
        }
        let first_view = doc["bufferViews"].as_array().unwrap().len();
        doc["bufferViews"].as_array_mut().unwrap().extend([
            json!({"buffer":0,"byteOffset":start,"byteLength":8}),
            json!({"buffer":0,"byteOffset":start+8,"byteLength":24}),
        ]);
        let first_accessor = doc["accessors"].as_array().unwrap().len();
        doc["accessors"].as_array_mut().unwrap().extend([
            json!({"bufferView":first_view,"componentType":5120,"normalized":true,"count":2,"type":"VEC4"}),
            json!({"bufferView":first_view+1,"componentType":5126,"count":2,"type":"VEC3"}),
        ]);
        doc["nodes"][0]["extensions"]["EXT_mesh_gpu_instancing"]["attributes"] = json!({
            "TRANSLATION":1, "ROTATION":first_accessor, "SCALE":first_accessor+1
        });
    });
    let placements = load_glb(&bytes, GltfOptions::default())
        .unwrap()
        .instances()
        .map(|(world, _, _)| world)
        .collect::<Vec<_>>();
    assert_eq!(
        placements[0].transform_point3(Vec3::X),
        Vec3::new(2., 0., 0.)
    );
    assert_eq!(
        placements[1].transform_point3(Vec3::X),
        Vec3::new(-1., 0., 0.)
    );
}

fn strided_instances() -> Vec<u8> {
    with_instances(add_strided_translation)
}

fn add_strided_translation(doc: &mut Value, bin: &mut Vec<u8>) {
    let start = bin.len();
    for (x, pad) in [(1.0_f32, 99.0_f32), (3.0, 99.0)] {
        for value in [pad, x, 0.0, 0.0] {
            bin.extend_from_slice(&value.to_le_bytes());
        }
    }
    let view = doc["bufferViews"].as_array().unwrap().len();
    doc["bufferViews"].as_array_mut().unwrap().push(json!({
        "buffer":0,"byteOffset":start,"byteLength":32,"byteStride":16
    }));
    let accessor = doc["accessors"].as_array().unwrap().len();
    doc["accessors"].as_array_mut().unwrap().push(json!({
        "bufferView":view,"byteOffset":4,"componentType":5126,"count":2,"type":"VEC3"
    }));
    doc["nodes"][0]["extensions"]["EXT_mesh_gpu_instancing"]["attributes"]["TRANSLATION"] =
        json!(accessor);
}

#[test]
fn signed_short_and_float_rotation_accessors_are_accepted() {
    let rotations = [
        (
            5122,
            true,
            [0_i16, 0, 0, i16::MAX, 0, i16::MAX, 0, 0]
                .into_iter()
                .flat_map(i16::to_le_bytes)
                .collect::<Vec<_>>(),
        ),
        (
            5126,
            false,
            [0.0_f32, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        ),
    ];
    for (component, normalized, values) in rotations {
        let bytes = with_instances(|doc, bin| {
            let start = bin.len();
            let length = values.len();
            bin.extend(values);
            let view = doc["bufferViews"].as_array().unwrap().len();
            doc["bufferViews"].as_array_mut().unwrap().push(json!({
                "buffer":0,"byteOffset":start,"byteLength":length
            }));
            let accessor = doc["accessors"].as_array().unwrap().len();
            doc["accessors"].as_array_mut().unwrap().push(json!({
                "bufferView":view,"componentType":component,"normalized":normalized,
                "count":2,"type":"VEC4"
            }));
            doc["nodes"][0]["extensions"]["EXT_mesh_gpu_instancing"]["attributes"] =
                json!({"ROTATION":accessor});
        });
        let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
        let directions = asset
            .instances()
            .map(|(m, _, _)| m.transform_vector3(Vec3::X))
            .collect::<Vec<_>>();
        assert_eq!(directions, [Vec3::X, -Vec3::X]);
    }
}

#[test]
fn instancing_accessors_honor_stride_and_accessor_offsets() {
    let positions = load_glb(&strided_instances(), GltfOptions::default())
        .unwrap()
        .instances()
        .map(|(world, _, _)| world.w_axis.truncate())
        .collect::<Vec<_>>();
    assert_eq!(positions, [Vec3::X, Vec3::X * 3.]);
}

#[test]
fn defaults_and_custom_instance_attributes_do_not_change_placement() {
    let bytes = with_instances(|doc, _| {
        doc["nodes"][0]["extensions"]["EXT_mesh_gpu_instancing"]["attributes"] = json!({"_TAG":1});
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(asset.instances().count(), 2);
    assert!(
        asset
            .instances()
            .all(|(world, _, _)| world == Mat4::IDENTITY)
    );
}

#[test]
fn rejects_mismatched_counts_including_custom_streams() {
    for semantic in ["SCALE", "_TAG"] {
        assert_invalid(&with_instances(|doc, _| {
            doc["nodes"][0]["extensions"]["EXT_mesh_gpu_instancing"]["attributes"][semantic] =
                json!(0);
        }));
    }
}

#[test]
fn rejects_invalid_instance_formats() {
    for (field, value) in [
        ("type", json!("VEC2")),
        ("componentType", json!(5123)),
        ("normalized", json!(true)),
    ] {
        assert_invalid(&with_instances(|doc, _| doc["accessors"][1][field] = value));
    }
}

#[test]
fn rejects_malformed_instance_attributes_and_invalid_references() {
    for attributes in [
        json!([]),
        json!({}),
        json!({"TRANSLATION":99}),
        json!({"_TAG":99}),
        json!({"ROTATION":1}),
        json!({"SCALE":"1"}),
    ] {
        assert_invalid(&with_instances(|doc, _| {
            doc["nodes"][0]["extensions"]["EXT_mesh_gpu_instancing"]["attributes"] = attributes;
        }));
    }
}

#[test]
fn instanced_node_needs_a_mesh() {
    assert_invalid(&with_instances(|doc, _| {
        doc["nodes"][0].as_object_mut().unwrap().remove("mesh");
    }));
}

#[test]
fn rejects_nonfinite_and_nonunit_instance_rotations() {
    for w in [f32::INFINITY, 2.0, 0.0] {
        let bytes = with_instances(|doc, bin| {
            let start = bin.len();
            bin.extend(
                [0.0, 0.0, 0.0, w, 0.0, 0.0, 0.0, 1.0]
                    .into_iter()
                    .flat_map(f32::to_le_bytes),
            );
            doc["bufferViews"]
                .as_array_mut()
                .unwrap()
                .push(json!({"buffer":0,"byteOffset":start,"byteLength":32}));
            doc["accessors"]
                .as_array_mut()
                .unwrap()
                .push(json!({"bufferView":2,"componentType":5126,"count":2,"type":"VEC4"}));
            doc["nodes"][0]["extensions"]["EXT_mesh_gpu_instancing"]["attributes"] =
                json!({"ROTATION":2});
        });
        assert_invalid(&bytes);
    }
}

#[test]
fn rejects_nonfinite_placement_after_world_composition() {
    assert_invalid(&with_instances(|doc, _| {
        doc["nodes"][0]["scale"] = json!([f32::MAX, 1, 1]);
    }));
}

#[test]
fn dense_instances_remain_a_single_node_and_repeat_mesh_placements() {
    let bytes = with_instances(|doc, bin| {
        let count = 64;
        bin.resize(bin.len() - 24 + count * 12, 0);
        doc["bufferViews"][1]["byteLength"] = json!(count * 12);
        doc["accessors"][1]["count"] = json!(count);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(asset.nodes().len(), 1);
    assert_eq!(asset.instances().count(), 64);
}

#[test]
fn nodes_sharing_an_instance_stream_each_consume_the_placement_budget() {
    let bytes = hardening::edit_glb(&triangle_glb(), |doc, bin| {
        let count = 50_001;
        let start = bin.len();
        bin.resize(start + count * 12, 0);
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["bufferViews"].as_array_mut().unwrap().push(json!({
            "buffer": 0, "byteOffset": start, "byteLength": count * 12
        }));
        doc["accessors"].as_array_mut().unwrap().push(json!({
            "bufferView": 1, "componentType": 5126, "count": count, "type": "VEC3"
        }));
        doc["extensionsUsed"] = json!(["EXT_mesh_gpu_instancing"]);
        let node = json!({"mesh":0,"extensions":{
            "EXT_mesh_gpu_instancing":{"attributes":{"TRANSLATION":1}}
        }});
        // Include the orphan: all-node iteration can still reach its placements.
        doc["nodes"] = json!([node, node]);
    });
    let result = load_glb(&bytes, GltfOptions::default());
    assert!(
        matches!(
            result,
            Err(GltfError::Limit {
                resource: "mesh instances",
                limit: 100_000
            })
        ),
        "expected aggregate mesh instance limit, got {:?}",
        result.err()
    );
}
