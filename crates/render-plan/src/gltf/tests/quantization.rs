use serde_json::{Value, json};

use super::{hardening::edit_glb, stock_and_tangents::textured, *};

const EXTENSION: &str = "KHR_mesh_quantization";
const FORMATS: [(u32, i32, i32); 4] = [
    (5120, -128, 127),
    (5121, 0, 255),
    (5122, -32768, 32767),
    (5123, 0, 65535),
];

fn declare(doc: &mut Value) {
    doc["extensionsUsed"] = json!([EXTENSION]);
    doc["extensionsRequired"] = json!([EXTENSION]);
}

// Leave a nonzero prefix and pad each record to catch reads that ignore the layout.
fn attribute<const N: usize>(
    base: &[u8],
    semantic: &str,
    component: u32,
    normalized: bool,
    rows: &[[i32; N]],
) -> Vec<u8> {
    edit_glb(base, |doc, bin| {
        declare(doc);
        let width = match component {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            _ => 4,
        };
        let stride = (N * width).next_multiple_of(4);
        let start = bin.len();
        bin.extend([0xee; 4]);
        for row in rows {
            for lane in row {
                bin.extend_from_slice(&lane.to_le_bytes()[..width]);
            }
            bin.resize(bin.len().next_multiple_of(4), 0xee);
        }
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        let views = doc["bufferViews"].as_array_mut().unwrap();
        let view = views.len();
        views.push(
            json!({"buffer":0,"byteOffset":start,"byteLength":bin.len()-start,"byteStride":stride}),
        );
        let mut accessor = json!({"bufferView":view,"byteOffset":4,"componentType":component,
            "normalized":normalized,"count":rows.len(),"type":format!("VEC{N}")});
        if semantic == "POSITION" {
            accessor["min"] = json!([rows[0][0], 0, 0]);
            accessor["max"] = json!([rows[1][0], rows[2][1], 0]);
        }
        let accessors = doc["accessors"].as_array_mut().unwrap();
        let index = accessors.len();
        accessors.push(accessor);
        doc["meshes"][0]["primitives"][0]["attributes"][semantic] = json!(index);
    })
}

fn positions() -> Vec<u8> {
    attribute(
        &triangle_glb(),
        "POSITION",
        5120,
        true,
        &[[0, 0, 0], [127, 0, 0], [0, 127, 0]],
    )
}

fn invalid(bytes: &[u8]) {
    let error = load_glb(bytes, GltfOptions::default()).unwrap_err();
    assert!(matches!(error, GltfError::Invalid(_)), "{error}");
}

#[test]
fn raw_and_normalized_integer_positions_keep_full_precision_and_round_once() {
    for (component, min, max) in FORMATS {
        for normalized in [false, true] {
            let bytes = attribute(
                &triangle_glb(),
                "POSITION",
                component,
                normalized,
                &[[min, 0, 0], [max, 0, 0], [0, 17, 0]],
            );
            let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
            assert_eq!(asset.required_extensions(), &[EXTENSION]);
            let p = &asset.meshes()[0].primitives[0];
            let lo = if normalized { min.signum() } else { min };
            let hi = if normalized { 1 } else { max };
            let y = if normalized {
                17.0 / max.to_f32().unwrap()
            } else {
                17.0
            };
            assert_eq!(
                Vec3::from_array(p.positions()[0]),
                Vec3::X * lo.to_f32().unwrap()
            );
            assert_eq!(
                Vec3::from_array(p.positions()[1]),
                Vec3::X * hi.to_f32().unwrap()
            );
            assert_eq!(p.positions()[2][1].to_bits(), y.to_bits());
            let vertices = p.mesh().lods()[0].vertices();
            assert_eq!(
                vertices[0].position_millimeters,
                [i64::from(lo) * 1000, 0, 0]
            );
            assert_eq!(
                vertices[2].position_millimeters[1],
                (f64::from(y) * 1000.).round().to_i64().unwrap()
            );
            assert_eq!(vertices[0].normal_micro, [0, 0, 1_000_000]);
        }
    }
}

#[test]
fn indexed_mesh_keeps_dequantization_in_node_world_and_local_bounds_in_engine_space() {
    let source = attribute(
        &quad(5123, json!({}), &[]),
        "POSITION",
        5123,
        false,
        &[[0, 0, 0], [8, 0, 0], [8, 4, 0], [0, 4, 0]],
    );
    let bytes = edit_glb(&source, |doc, _| {
        doc["nodes"][0]["scale"] = json!([0.25, 0.5, 1]);
    });
    let options = GltfOptions {
        space: GltfSpace::EngineScene,
        ..GltfOptions::default()
    };
    let asset = load_glb(&bytes, options).unwrap();
    let (world, p, _) = asset.instances().next().unwrap();
    let lod = &p.mesh().lods()[0];
    assert_eq!(lod.indices(), [0, 1, 2, 0, 2, 3]);
    assert_eq!(lod.vertices()[2].position_millimeters, [8000, 0, 4000]);
    assert_eq!(p.bounds, ([0.; 3], [8000., 0., 4000.]));
    assert_eq!(
        world.transform_point3(Vec3::from_array(p.positions()[2])),
        Vec3::new(4000., -3000., 4000.)
    );
    assert_eq!(
        p.colors().unwrap()[0][1].to_bits(),
        (128.0_f32 / 255.0).to_bits()
    );
}

#[test]
fn signed_normal_and_tangent_minima_keep_handedness_in_both_spaces() {
    for (component, min, max) in [(5120, -128, 127), (5122, -32768, 32767)] {
        let normal = attribute(
            &triangle_glb(),
            "NORMAL",
            component,
            true,
            &[[0, 0, min]; 3],
        );
        let bytes = attribute(&normal, "TANGENT", component, true, &[[0, max, 0, min]; 3]);
        for (space, normal, tangent) in [
            (
                GltfSpace::Authored,
                [0, 0, -1_000_000],
                [0, 1_000_000, 0, -1_000_000],
            ),
            (
                GltfSpace::EngineScene,
                [0, 1_000_000, 0],
                [0, 0, 1_000_000, -1_000_000],
            ),
        ] {
            let options = GltfOptions {
                space,
                ..GltfOptions::default()
            };
            let asset = load_glb(&bytes, options).unwrap();
            let vertex = &asset.meshes()[0].primitives[0].mesh().lods()[0].vertices()[1];
            assert_eq!(vertex.normal_micro, normal);
            assert_eq!(vertex.tangent_micro, Some(tangent));
        }
    }
}

#[test]
fn raw_and_normalized_signed_and_unsigned_uvs_follow_flat_normal_reindexing() {
    let source = edit_glb(&quad(5123, json!({}), &[]), |doc, _| {
        doc["meshes"][0]["primitives"][0]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("NORMAL");
    });
    for (component, min, max) in FORMATS {
        let rows = [[min, 0], [max, 0], [max, 17], [min, 17]];
        let raw = attribute(&source, "TEXCOORD_0", component, false, &rows);
        let bytes = attribute(&raw, "TEXCOORD_1", component, true, &rows);
        let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
        let p = &asset.meshes()[0].primitives[0];
        assert_eq!(p.mesh().lods()[0].indices(), [0, 1, 2, 3, 4, 5]);
        for (corner, index) in [0, 1, 2, 0, 2, 3].into_iter().enumerate() {
            let raw = rows[index].map(|n| n.to_f32().unwrap());
            let unit = raw.map(|v| (v / max.to_f32().unwrap()).max(-1.));
            assert_eq!(
                p.uv0().unwrap()[corner].map(f32::to_bits),
                raw.map(f32::to_bits)
            );
            assert_eq!(
                p.uv1().unwrap()[corner].map(f32::to_bits),
                unit.map(f32::to_bits)
            );
        }
    }
}

#[test]
fn higher_signed_uvs_drive_stock_normal_mapping_after_texture_transform() {
    let source = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"texCoord":2,"scale":[-0.5,0.5]}}}}));
    let raw = attribute(
        &source,
        "TEXCOORD_2",
        5120,
        false,
        &[[0, 0], [2, 0], [2, 2], [0, 2]],
    );
    let bytes = edit_glb(&raw, |doc, _| {
        doc["extensionsUsed"] = json!([EXTENSION, "KHR_texture_transform"]);
    });
    let mut parts = load_glb(&bytes, GltfOptions::default())
        .unwrap()
        .into_parts();
    let p = parts.meshes.pop().unwrap().primitives.pop().unwrap();
    assert_eq!(
        p.uv_set(2).unwrap()[1].map(f32::to_bits),
        [2., 0.].map(f32::to_bits)
    );
    let (mesh, _, losses) = p
        .into_stock_with_losses(&parts.materials[0], parts.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::GeneratedTangents]);
    let vertex = &mesh.lods()[0].vertices()[1];
    assert_eq!(vertex.texcoord_micro, [-1_000_000, 0]);
    assert_eq!(vertex.tangent_micro, Some([-1_000_000, 0, 0, 1_000_000]));
}

#[test]
fn sparse_signed_positions_decode_packed_replacements_over_implicit_zeros() {
    let bytes = edit_glb(&triangle_glb(), |doc, bin| {
        declare(doc);
        *bin = vec![1, 2, 0, 0, 127, 0, 0, 0, 127, 0];
        doc["buffers"][0]["byteLength"] = json!(10);
        doc["bufferViews"] = json!([{"buffer":0,"byteLength":2},
            {"buffer":0,"byteOffset":4,"byteLength":6}]);
        doc["accessors"][0] = json!({"componentType":5120,"normalized":true,"type":"VEC3",
            "count":3,"min":[0,0,0],"max":[127,127,0],"sparse":{"count":2,
            "indices":{"bufferView":0,"componentType":5121},"values":{"bufferView":1}}});
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let p = &asset.meshes()[0].primitives[0];
    assert_eq!(
        p.positions()
            .iter()
            .copied()
            .map(Vec3::from_array)
            .collect::<Vec<_>>(),
        [Vec3::ZERO, Vec3::X, Vec3::Y]
    );
}

#[test]
fn absent_or_used_only_extension_does_not_expand_core_formats() {
    for used in [false, true] {
        let bytes = edit_glb(&positions(), |doc, _| {
            let root = doc.as_object_mut().unwrap();
            root.remove("extensionsRequired");
            if !used {
                root.remove("extensionsUsed");
            }
        });
        invalid(&bytes);
    }
}

#[test]
fn missing_used_or_duplicate_required_quantization_is_invalid() {
    let missing = edit_glb(&positions(), |doc, _| {
        doc.as_object_mut().unwrap().remove("extensionsUsed");
    });
    invalid(&missing);
    let duplicate = edit_glb(&positions(), |doc, _| {
        doc["extensionsRequired"] = json!([EXTENSION, EXTENSION]);
    });
    let error = load_glb(&duplicate, GltfOptions::default()).unwrap_err();
    assert!(
        matches!(&error,GltfError::Invalid(reason) if reason.contains("duplicate") && reason.contains(EXTENSION)),
        "{error}"
    );
}

#[test]
fn quantization_does_not_admit_unsigned_or_unnormalized_frames_or_signed_colors() {
    let base = triangle_glb();
    for (component, normalized) in [(5121, true), (5123, true), (5120, false), (5122, false)] {
        invalid(&attribute(
            &base,
            "NORMAL",
            component,
            normalized,
            &[[0, 0, 1]; 3],
        ));
        invalid(&attribute(
            &base,
            "TANGENT",
            component,
            normalized,
            &[[1, 0, 0, 1]; 3],
        ));
    }
    invalid(&attribute(&base, "COLOR_0", 5120, true, &[[127; 4]; 3]));
    invalid(&attribute(&base, "TEXCOORD_0", 5125, false, &[[1, 2]; 3]));
    invalid(&attribute(
        &base,
        "POSITION",
        5125,
        false,
        &[[0, 0, 0], [1, 0, 0], [0, 1, 0]],
    ));
    invalid(&attribute(
        &base,
        "POSITION",
        5122,
        false,
        &[[0, 0], [1, 0], [0, 1]],
    ));
    invalid(&attribute(
        &base,
        "POSITION",
        5126,
        true,
        &[[0, 0, 0], [1, 0, 0], [0, 1, 0]],
    ));
}

#[test]
fn quantized_streams_still_require_vertex_alignment_and_matching_counts() {
    let packed = edit_glb(&positions(), |doc, _| {
        doc["bufferViews"][1]
            .as_object_mut()
            .unwrap()
            .remove("byteStride");
    });
    invalid(&packed);
    let short = attribute(&positions(), "TEXCOORD_0", 5122, true, &[[0, 0], [1, 0]]);
    invalid(&short);
}

#[test]
fn zero_normal_and_invalid_tangent_sign_keep_vertex_diagnostics() {
    let base = triangle_glb();
    let normal = attribute(&base, "NORMAL", 5120, true, &[[0, 0, 127]; 3]);
    let zero = attribute(
        &base,
        "NORMAL",
        5120,
        true,
        &[[0, 0, 127], [0, 0, 0], [0, 0, 127]],
    );
    let bad_w = attribute(
        &normal,
        "TANGENT",
        5120,
        true,
        &[[127, 0, 0, 127], [127, 0, 0, 0], [127, 0, 0, 127]],
    );
    for (bytes, expected) in [(zero, "NORMAL"), (bad_w, "TANGENT")] {
        let error = load_glb(&bytes, GltfOptions::default()).unwrap_err();
        assert!(
            matches!(error,GltfError::InvalidVertexFrame {mesh:0,primitive:0,vertex:1,attribute} if attribute==expected),
            "{error}"
        );
    }
}

#[test]
fn quantized_geometry_obeys_vertex_and_index_budgets() {
    let bytes = positions();
    for (limits, resource) in [
        (
            GltfLimits {
                max_vertices: 2,
                ..GltfLimits::default()
            },
            "vertices",
        ),
        (
            GltfLimits {
                max_indices: 2,
                ..GltfLimits::default()
            },
            "indices",
        ),
    ] {
        let error = load_glb(
            &bytes,
            GltfOptions {
                limits,
                ..GltfOptions::default()
            },
        )
        .unwrap_err();
        assert!(
            matches!(error, GltfError::Limit { resource: actual, limit:2 } if actual == resource),
            "{error}"
        );
    }
}
