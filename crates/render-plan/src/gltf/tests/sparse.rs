use serde_json::{Value, json};

use super::{hardening::edit_glb, *};

fn view(doc: &mut Value, bin: &mut Vec<u8>, bytes: &[u8]) -> usize {
    bin.resize(bin.len().next_multiple_of(4), 0);
    let offset = bin.len();
    bin.extend_from_slice(bytes);
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let views = doc["bufferViews"].as_array_mut().unwrap();
    views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":bytes.len()}));
    views.len() - 1
}

fn encoded(values: &[u32], component: u32) -> Vec<u8> {
    let width = match component {
        5121 => 1,
        5123 => 2,
        5125 => 4,
        _ => unreachable!(),
    };
    values
        .iter()
        .flat_map(|v| v.to_le_bytes().into_iter().take(width))
        .collect()
}

fn sparse_triangle(component: u32) -> Vec<u8> {
    edit_glb(&triangle_glb(), |doc, bin| {
        let indices = view(doc, bin, &encoded(&[1, 2], component));
        let points: Vec<_> = [2_f32, 0., 0., 0., 1., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let values = view(doc, bin, &points);
        let position = &mut doc["accessors"][0];
        position.as_object_mut().unwrap().remove("bufferView");
        position["max"] = json!([2, 1, 0]);
        position["sparse"] = json!({"count":2,
            "indices":{"bufferView":indices,"componentType":component},
            "values":{"bufferView":values}});
    })
}

fn invalid(bytes: &[u8], expected: &str) {
    let error = load_glb(bytes, GltfOptions::default()).unwrap_err();
    assert!(
        matches!(&error,GltfError::Invalid(reason) if reason.contains(expected)),
        "expected {expected}: {error}"
    );
}

#[test]
fn dense_triangle_still_generates_normals_and_indices() {
    let asset = load_glb(&triangle_glb(), GltfOptions::default()).unwrap();
    let lod = &asset.meshes()[0].primitives[0].mesh().lods()[0];
    assert_eq!(lod.indices(), [0, 1, 2]);
    assert_eq!(lod.vertices()[1].position_millimeters, [1000, 0, 0]);
    assert_eq!(lod.vertices()[0].normal_micro, [0, 0, 1_000_000]);
}

#[test]
fn zero_base_positions_and_all_unsigned_index_widths_load_in_engine_space() {
    for component in [5121, 5123, 5125] {
        let options = GltfOptions {
            space: GltfSpace::EngineScene,
            ..GltfOptions::default()
        };
        let asset = load_glb(&sparse_triangle(component), options).unwrap();
        let primitive = &asset.meshes()[0].primitives[0];
        let lod = &primitive.mesh().lods()[0];
        assert_eq!(lod.indices(), [0, 1, 2]);
        assert_eq!(lod.vertices()[0].position_millimeters, [0; 3]);
        assert_eq!(lod.vertices()[1].position_millimeters, [2000, 0, 0]);
        assert_eq!(lod.vertices()[2].position_millimeters, [0, 0, 1000]);
        assert_eq!(lod.vertices()[0].normal_micro, [0, -1_000_000, 0]);
        assert_eq!(primitive.bounds, ([0.; 3], [2000., 0., 1000.]));
    }
}

#[test]
fn packed_replacements_override_a_strided_base_with_independent_offsets() {
    let bytes = edit_glb(&triangle_glb(), |doc, bin| {
        let mut interleaved = Vec::new();
        for point in bin.chunks_exact(12) {
            interleaved.extend([9_u8; 4]);
            interleaved.extend_from_slice(point);
        }
        *bin = interleaved;
        doc["bufferViews"][0]["byteLength"] = json!(48);
        doc["bufferViews"][0]["byteStride"] = json!(16);
        let indices = view(doc, bin, &[99, 99, 0, 0, 1, 0]);
        let points: Vec<_> = [99_f32, 0., 0., 1., 2., 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let values = view(doc, bin, &points);
        let position = &mut doc["accessors"][0];
        position["byteOffset"] = json!(4);
        position["max"] = json!([2, 1, 1]);
        position["sparse"] = json!({"count":2,
            "indices":{"bufferView":indices,"componentType":5123,"byteOffset":2},
            "values":{"bufferView":values,"byteOffset":4}});
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let vertices = asset.meshes()[0].primitives[0].mesh().lods()[0].vertices();
    assert_eq!(vertices[0].position_millimeters, [0, 0, 1000]);
    assert_eq!(vertices[1].position_millimeters, [2000, 0, 0]);
    assert_eq!(vertices[2].position_millimeters, [0, 1000, 0]);
}

#[test]
fn normalized_uv_and_color_values_are_decoded_after_replacement() {
    let bytes = edit_glb(&quad(5123, json!({}), &[]), |doc, bin| {
        let indices = view(doc, bin, &[1, 3]);
        let uv = view(doc, bin, &[255, 0, 0, 255]);
        let color = view(doc, bin, &[0, 128, 255, 255, 255, 0, 0, 255]);
        for (accessor, values) in [(3, uv), (4, color)] {
            doc["accessors"][accessor]["sparse"] = json!({"count":2,
                "indices":{"bufferView":indices,"componentType":5121},
                "values":{"bufferView":values}});
        }
    });
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let primitive = &asset.meshes()[0].primitives[0];
    let uv = primitive.uv1().unwrap();
    assert_eq!(uv[1].map(f32::to_bits), [1., 0.].map(f32::to_bits));
    assert_eq!(uv[2].map(f32::to_bits), [1., 1.].map(f32::to_bits));
    assert_eq!(uv[3].map(f32::to_bits), [0., 1.].map(f32::to_bits));
    assert_eq!(
        primitive.colors().unwrap()[1].map(f32::to_bits),
        [0., 128. / 255., 1., 1.].map(f32::to_bits)
    );
}

fn indexed_quad(component: u32, zero_base: bool, last: u32) -> Vec<u8> {
    edit_glb(&quad(component, json!({}), &[]), |doc, bin| {
        let (slots, replacements): (&[u8], Vec<u8>) = if zero_base {
            (&[1, 2, 4, 5], encoded(&[1, 3, 2, last], component))
        } else {
            (&[2, 3, 5], encoded(&[3, 1, last], component))
        };
        let indices = view(doc, bin, slots);
        let values = view(doc, bin, &replacements);
        let accessor = &mut doc["accessors"][5];
        if zero_base {
            accessor.as_object_mut().unwrap().remove("bufferView");
        }
        accessor["sparse"] = json!({"count":slots.len(),
            "indices":{"bufferView":indices,"componentType":5121},
            "values":{"bufferView":values}});
    })
}

#[test]
fn primitive_indices_patch_packed_and_zero_bases() {
    for component in [5121, 5123, 5125] {
        for zero in [false, true] {
            let bytes = indexed_quad(component, zero, 3);
            let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
            let lod = &asset.meshes()[0].primitives[0].mesh().lods()[0];
            assert_eq!(lod.indices(), [0, 1, 3, u32::from(!zero), 2, 3]);
        }
    }
}

#[test]
fn logical_counts_obey_geometry_limits() {
    for (bytes, limits, expected, cap) in [
        (
            sparse_triangle(5121),
            GltfLimits {
                max_vertices: 2,
                ..GltfLimits::default()
            },
            "vertices",
            2,
        ),
        (
            indexed_quad(5123, true, 3),
            GltfLimits {
                max_indices: 5,
                ..GltfLimits::default()
            },
            "indices",
            5,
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
            matches!(error,GltfError::Limit{resource,limit} if resource == expected && limit == cap),
            "{error}"
        );
    }
}

#[test]
fn rejects_nonfinite_replacement_positions() {
    let bytes = edit_glb(&sparse_triangle(5121), |_, bin| {
        bin[40..44].copy_from_slice(&f32::INFINITY.to_le_bytes());
    });
    invalid(&bytes, "nonfinite");
}

#[test]
fn rejects_reserved_and_out_of_range_primitive_index_values() {
    for component in [5121, 5123, 5125] {
        invalid(&indexed_quad(component, false, u32::MAX), "reserved index");
        invalid(&indexed_quad(component, true, 4), "triangle list");
    }
}

#[test]
fn rejects_invalid_sparse_counts_and_missing_base_offsets() {
    for (path, value) in [
        ("/sparse/count", 0),
        ("/sparse/count", 4),
        ("/byteOffset", 4),
    ] {
        let bytes = edit_glb(&sparse_triangle(5123), |doc, _| {
            let accessor = &mut doc["accessors"][0];
            accessor["byteOffset"] = json!(0);
            *accessor.pointer_mut(path).unwrap() = json!(value);
        });
        invalid(&bytes, "sparse");
    }
}

#[test]
fn rejects_invalid_sparse_index_component_types() {
    for component in [5120, 5122, 5126] {
        let bytes = edit_glb(&sparse_triangle(5125), |doc, _| {
            doc["accessors"][0]["sparse"]["indices"]["componentType"] = json!(component);
        });
        invalid(&bytes, "sparse");
    }
}

#[test]
fn replacement_slots_must_increase_and_stay_inside_the_accessor() {
    for slots in [[1_u8, 1], [2, 0], [0, 3]] {
        let bytes = edit_glb(&sparse_triangle(5121), |_, bin| {
            bin[36..38].copy_from_slice(&slots);
        });
        invalid(&bytes, "sparse");
    }
}

#[test]
fn sparse_views_must_be_packed_untargeted_and_long_enough() {
    for (index, length) in [(1, 3), (2, 23)] {
        for (field, value) in [
            ("byteLength", length),
            ("byteStride", 12),
            ("target", 34962),
        ] {
            let bytes = edit_glb(&sparse_triangle(5123), |doc, _| {
                doc["bufferViews"][index][field] = json!(value);
            });
            invalid(&bytes, "sparse");
        }
    }
}

#[test]
fn sparse_offsets_must_align_and_fit_inside_their_views() {
    for (name, offset) in [
        ("indices", 1),
        ("values", 2),
        ("indices", u32::MAX - 1),
        ("values", u32::MAX - 3),
    ] {
        let bytes = edit_glb(&sparse_triangle(5123), |doc, _| {
            let sparse = &mut doc["accessors"][0]["sparse"];
            sparse["count"] = json!(1);
            sparse[name]["byteOffset"] = json!(offset);
        });
        invalid(&bytes, "sparse");
    }
}

#[test]
fn unused_sparse_accessors_are_checked_even_with_valid_view_references() {
    let bytes = edit_glb(&sparse_triangle(5121), |doc, bin| {
        let mut dense = doc["accessors"][0].clone();
        dense.as_object_mut().unwrap().remove("sparse");
        dense["bufferView"] = json!(0);
        dense["max"] = json!([1, 1, 0]);
        doc["accessors"].as_array_mut().unwrap().push(dense);
        doc["meshes"][0]["primitives"][0]["attributes"]["POSITION"] = json!(1);
        bin[37] = 1;
    });
    invalid(&bytes, "sparse");
}

#[test]
fn shared_sparse_views_still_count_toward_the_validation_limit() {
    let bytes = hardening::edit_glb(&triangle_glb(), |doc, bin| {
        // Each unused accessor requires a separate scan of the same packed indices.
        let start = bin.len();
        bin.extend((0..60_000_u16).flat_map(u16::to_le_bytes));
        let values = bin.len();
        bin.resize(values + 60_000, 0);
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["bufferViews"].as_array_mut().unwrap().extend([
            json!({"buffer":0,"byteOffset":start,"byteLength":120_000}),
            json!({"buffer":0,"byteOffset":values,"byteLength":60_000}),
        ]);
        let accessor = json!({
            "componentType":5121,"type":"SCALAR","count":60_000,
            "sparse":{"count":60_000,"indices":{"bufferView":1,"componentType":5123},
                      "values":{"bufferView":2}}
        });
        doc["accessors"]
            .as_array_mut()
            .unwrap()
            .extend(std::iter::repeat_n(accessor, 201));
    });
    let error = load_glb(&bytes, GltfOptions::default()).unwrap_err();
    assert!(
        matches!(
            error,
            GltfError::Limit {
                resource: "sparse entries",
                limit: 12_000_000
            }
        ),
        "{error}"
    );
}
