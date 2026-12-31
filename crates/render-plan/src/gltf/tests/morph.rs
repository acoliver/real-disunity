use serde_json::{Value, json};

use super::{hardening::edit_glb, *};

fn morph_glb(base: &[u8], targets: &[(&str, [[f32; 3]; 3])], weights: Option<Value>) -> Vec<u8> {
    edit_glb(base, |doc, bin| {
        let mut target = serde_json::Map::new();
        for (semantic, rows) in targets {
            let start = bin.len();
            for row in rows {
                for value in row {
                    bin.extend_from_slice(&value.to_le_bytes());
                }
            }
            let views = doc["bufferViews"].as_array_mut().unwrap();
            let view = views.len();
            views.push(json!({"buffer":0,"byteOffset":start,"byteLength":36}));
            let accessors = doc["accessors"].as_array_mut().unwrap();
            let accessor = accessors.len();
            accessors.push(json!({"bufferView":view,"componentType":5126,"count":3,"type":"VEC3"}));
            if *semantic == "POSITION" {
                let bounds = |combine: fn(f32, f32) -> f32| {
                    [0, 1, 2].map(|i| rows.iter().map(|row| row[i]).reduce(combine).unwrap())
                };
                accessors[accessor]["min"] = json!(bounds(f32::min));
                accessors[accessor]["max"] = json!(bounds(f32::max));
            }
            target.insert((*semantic).to_owned(), json!(accessor));
        }
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["meshes"][0]["primitives"][0]["targets"] = json!([target]);
        if let Some(weights) = weights {
            doc["meshes"][0]["weights"] = weights;
        }
    })
}

fn delta(x: f32, y: f32, z: f32) -> [[f32; 3]; 3] {
    [[x, y, z]; 3]
}

fn invalid(bytes: &[u8]) {
    let error = load_glb(bytes, GltfOptions::default()).unwrap_err();
    assert!(matches!(error, GltfError::Invalid(_)), "{error}");
}

fn positions(asset: &GltfAsset) -> &[[f32; 3]] {
    asset.meshes()[0].primitives[0].positions()
}

fn vertex_positions(asset: &GltfAsset) -> Vec<[i64; 3]> {
    asset.meshes()[0].primitives[0].mesh().lods()[0]
        .vertices()
        .iter()
        .map(|vertex| vertex.position_millimeters)
        .collect()
}

#[test]
fn mesh_weights_apply_to_authored_positions_and_bounds_and_missing_weights_are_zero() {
    let bytes = morph_glb(
        &triangle_glb(),
        &[("POSITION", delta(0.25, 0.5, 0.0))],
        Some(json!([2.0])),
    );
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(
        positions(&asset)[0].map(f32::to_bits),
        [0.5, 1.0, 0.0].map(f32::to_bits)
    );
    assert_eq!(
        asset.meshes()[0].primitives[0].bounds,
        ([0.5, 1.0, 0.0], [1.5, 2.0, 0.0])
    );
    assert_eq!(vertex_positions(&asset)[0], [500, 1000, 0]);

    let no_weights = morph_glb(
        &triangle_glb(),
        &[("POSITION", delta(0.25, 0.5, 0.0))],
        None,
    );
    let defaulted = load_glb(&no_weights, GltfOptions::default()).unwrap();
    assert_eq!(
        positions(&defaulted)[0].map(f32::to_bits),
        [0.0; 3].map(f32::to_bits)
    );
}

#[test]
fn negative_and_above_one_weights_and_node_overrides_pose_shared_meshes() {
    let source = morph_glb(
        &triangle_glb(),
        &[("POSITION", delta(1.0, 0.0, 0.0))],
        Some(json!([0.5])),
    );
    let bytes = edit_glb(&source, |doc, _| {
        doc["nodes"] = json!([{"mesh":0,"weights":[-1.0]}, {"mesh":0,"weights":[2.0]}, {"mesh":0,"weights":[-1.0]}]);
        doc["scenes"][0]["nodes"] = json!([0, 1, 2]);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(asset.instances().count(), 3);
    assert_eq!(asset.meshes().len(), 3);
    assert_ne!(asset.nodes()[0].mesh, asset.nodes()[1].mesh);
    assert_eq!(asset.nodes()[0].mesh, asset.nodes()[2].mesh);
    let xs = asset
        .instances()
        .map(|(_, p, _)| p.positions()[0][0].to_bits())
        .collect::<Vec<_>>();
    assert_eq!(
        xs,
        [
            (-1.0_f32).to_bits(),
            2.0_f32.to_bits(),
            (-1.0_f32).to_bits()
        ]
    );
    assert_eq!(
        asset.meshes()[0].primitives[0].positions()[0][0].to_bits(),
        0.5_f32.to_bits()
    );
}

#[test]
fn position_delta_precedes_generated_normals_and_millimeter_rounding_in_both_spaces() {
    let bytes = morph_glb(
        &triangle_glb(),
        &[("POSITION", [[0.0004, 0.0007, 0.0], [0.0; 3], [0.0; 3]])],
        Some(json!([1.0])),
    );
    let authored = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(
        positions(&authored)[0].map(f32::to_bits),
        [0.0004, 0.0007, 0.0].map(f32::to_bits)
    );
    assert_eq!(vertex_positions(&authored)[0], [0, 1, 0]);

    // Sum both sub-millimetre shifts before rounding to the packed vertex.
    let twice = edit_glb(&bytes, |doc, _| {
        doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":1},{"POSITION":1}]);
        doc["meshes"][0]["weights"] = json!([1., 1.]);
    });
    let summed = load_glb(&twice, GltfOptions::default()).unwrap();
    assert_eq!(vertex_positions(&summed)[0], [1, 1, 0]);

    let tilted = morph_glb(
        &triangle_glb(),
        &[("POSITION", [[0.0; 3], [0.0; 3], [0.0, 0.0, 1.0]])],
        Some(json!([1.0])),
    );
    let engine = load_glb(
        &tilted,
        GltfOptions {
            space: GltfSpace::EngineScene,
            ..GltfOptions::default()
        },
    )
    .unwrap();
    let p = &engine.meshes()[0].primitives[0];
    assert_eq!(p.bounds, ([0., -1000., 0.], [1000., 0., 1000.]));
    assert_eq!(
        p.positions()[2].map(f32::to_bits),
        [0., -1000., 1000.].map(f32::to_bits)
    );
    assert_eq!(
        p.mesh().lods()[0].vertices()[0].normal_micro,
        [0, -707_107, -707_107]
    );
}

#[test]
fn normal_and_tangent_deltas_renormalize_xyz_and_preserve_tangent_w() {
    let base = stock_and_tangents::with_tangents(&quad(5123, json!({}), &[]), [1., 0., 0., -1.]);
    let bytes = edit_glb(&base, |doc, _| {
        // Use the quad positions as a pair of deltas. At +Y the two axes
        // tilt toward +Y by equal amounts and retain the original sign.
        doc["meshes"][0]["primitives"][0]["targets"] = json!([{"NORMAL":0}, {"TANGENT":0}]);
        doc["meshes"][0]["weights"] = json!([1., 1.]);
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let vertex = &asset.meshes()[0].primitives[0].mesh().lods()[0].vertices()[3];
    assert_eq!(vertex.normal_micro, [0, 707_107, 707_107]);
    assert_eq!(
        vertex.tangent_micro,
        Some([707_107, 707_107, 0, -1_000_000])
    );
}

#[test]
fn sparse_and_quantized_signed_byte_target_deltas_are_supported() {
    let bytes = edit_glb(&triangle_glb(), |doc, bin| {
        doc["extensionsUsed"] = json!(["KHR_mesh_quantization"]);
        doc["extensionsRequired"] = json!(["KHR_mesh_quantization"]);
        let start = bin.len();
        bin.extend([1_u8, 0, 0, 0, 1, 0, 0]);
        let views = doc["bufferViews"].as_array_mut().unwrap();
        views.push(json!({"buffer":0,"byteOffset":start,"byteLength":1}));
        views.push(json!({"buffer":0,"byteOffset":start+4,"byteLength":3}));
        let slots = views.len() - 2;
        let index = doc["accessors"].as_array().unwrap().len();
        doc["accessors"].as_array_mut().unwrap().push(json!({
            "componentType":5120,"normalized":true,"count":3,"type":"VEC3",
            "min":[0,0,0],"max":[1,0,0],"sparse":{"count":1,
                "indices":{"bufferView":slots,"componentType":5121},
                "values":{"bufferView":slots+1}}
        }));
        doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":index}]);
        doc["meshes"][0]["weights"] = json!([1.0]);
        doc["buffers"][0]["byteLength"] = json!(bin.len());
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert_eq!(
        positions(&asset)[0].map(f32::to_bits),
        [0.0; 3].map(f32::to_bits)
    );
    assert_eq!(
        positions(&asset)[1][0].to_bits(),
        (1.0_f32 + 1.0 / 127.0).to_bits()
    );
}

#[test]
fn malformed_morph_weights_targets_and_references_are_invalid() {
    let good = morph_glb(
        &triangle_glb(),
        &[("POSITION", delta(1.0, 0.0, 0.0))],
        Some(json!([1.0])),
    );
    for (pointer, value) in [
        ("/meshes/0/weights", json!([])),
        ("/meshes/0/primitives/0/targets", json!([{}])),
        ("/meshes/0/primitives/0/targets/0/POSITION", json!(99)),
        ("/meshes/0/primitives/0/targets/0", json!({"NORMAL":1})),
        ("/accessors/1/min", json!([2, 0, 0])),
        ("/nodes/0", json!({"mesh":0,"weights":[1,2]})),
        ("/nodes/0", json!({"weights":[1]})),
    ] {
        invalid(&edit_glb(&good, |doc, _| {
            *doc.pointer_mut(pointer).unwrap() = value;
        }));
    }
    invalid(&edit_glb(&good, |doc, _| {
        doc["meshes"][0]["primitives"]
            .as_array_mut()
            .unwrap()
            .push(json!({"attributes":{"POSITION":0}}));
    }));
}

#[test]
fn mismatched_target_counts_formats_and_nonfinite_zero_weight_deltas_are_invalid() {
    let good = morph_glb(
        &triangle_glb(),
        &[("POSITION", delta(1., 0., 0.))],
        Some(json!([0.])),
    );
    for (key, value) in [
        ("count", json!(2)),
        ("type", json!("VEC2")),
        ("componentType", json!(5125)),
    ] {
        invalid(&edit_glb(&good, |doc, _| {
            doc["accessors"][1][key] = value;
        }));
    }
    invalid(&edit_glb(&good, |_, bin| {
        bin[36..40].copy_from_slice(&f32::NAN.to_le_bytes());
    }));
    invalid(&edit_glb(&triangle_glb(), |doc, _| {
        doc["meshes"][0]["weights"] = json!([1.0]);
    }));
}

#[test]
fn aggregate_vertex_limit_counts_distinct_poses_but_deduplicates_equal_poses() {
    let source = morph_glb(
        &triangle_glb(),
        &[("POSITION", delta(1.0, 0.0, 0.0))],
        Some(json!([0.0])),
    );
    let bytes = edit_glb(&source, |doc, _| {
        doc["nodes"] = json!([{"mesh":0,"weights":[0.0]}, {"mesh":0,"weights":[1.0]}, {"mesh":0,"weights":[0.0]}]);
        doc["scenes"][0]["nodes"] = json!([0, 1, 2]);
    });
    let error = load_glb(
        &bytes,
        GltfOptions {
            limits: GltfLimits {
                max_vertices: 5,
                ..GltfLimits::default()
            },
            ..GltfOptions::default()
        },
    )
    .unwrap_err();
    assert!(
        matches!(
            error,
            GltfError::Limit {
                resource: "vertices",
                limit: 5
            }
        ),
        "{error}"
    );
    let asset = load_glb(
        &bytes,
        GltfOptions {
            limits: GltfLimits {
                max_vertices: 6,
                ..GltfLimits::default()
            },
            ..GltfOptions::default()
        },
    )
    .unwrap();
    let parts = asset.into_parts();
    assert_eq!(parts.mesh_placements().count(), 3);
}
