use serde_json::json;

use super::{hardening::edit_glb, *};

#[test]
fn zero_area_face_without_authored_normals_names_the_triangle() {
    let with_normals = edit_glb(&quad(5123, json!({}), &[]), |_, bin| {
        bin[154..156].copy_from_slice(&2_u16.to_le_bytes());
    });
    load_glb(&with_normals, GltfOptions::default()).unwrap();
    let without_normals = edit_glb(&with_normals, |doc, _| {
        let mut mesh = doc["meshes"][0].clone();
        let mut primitive = mesh["primitives"][0].clone();
        primitive["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("NORMAL");
        mesh["primitives"].as_array_mut().unwrap().push(primitive);
        doc["meshes"].as_array_mut().unwrap().push(mesh);
    });
    assert!(matches!(
        load_glb(&without_normals, GltfOptions::default()),
        Err(GltfError::DegenerateTriangle {
            mesh: 1,
            primitive: 1,
            triangle: 1
        })
    ));
}

#[test]
fn node_matrix_is_mutually_exclusive_with_each_trs_field() {
    for (field, value) in [
        ("translation", json!([0, 0, 0])),
        ("rotation", json!([0, 0, 0, 1])),
        ("scale", json!([1, 1, 1])),
    ] {
        let source = edit_glb(&triangle_glb(), |doc, _| {
            doc["nodes"][0]["matrix"] = json!([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
        });
        load_glb(&source, GltfOptions::default()).unwrap();
        let mixed = edit_glb(&source, |doc, _| doc["nodes"][0][field] = value);
        assert!(
            matches!(
                load_glb(&mixed, GltfOptions::default()),
                Err(GltfError::Invalid(reason)) if reason.contains("node 0") && reason.contains("matrix") && reason.contains(field)
            ),
            "matrix with {field}"
        );
    }
}

#[test]
fn node_rotation_quaternion_requires_unit_length_with_roundoff_tolerance() {
    for rotation in [
        json!([0, 0, 0, 0]),
        json!([0, 0, 0, 1.0002]),
        json!([0.5, 0.5, 0.5, 0.4]),
    ] {
        let source = edit_glb(&triangle_glb(), |doc, _| {
            doc["nodes"][0]["rotation"] = rotation;
        });
        assert!(matches!(
            load_glb(&source, GltfOptions::default()),
            Err(GltfError::Invalid(reason)) if reason.contains("node 0") && reason.contains("rotation")
        ));
    }
    let source = edit_glb(&triangle_glb(), |doc, _| {
        let lane = std::f64::consts::FRAC_1_SQRT_2 * 1.000_05;
        doc["nodes"][0]["rotation"] = json!([0, 0, lane, lane]);
    });
    load_glb(&source, GltfOptions::default()).unwrap();
}

#[test]
fn millimetre_rounding_reports_collapsed_and_reversed_triangles_without_dropping_them() {
    for (points, counts) in [
        ([[0.0_f32, 0.0], [0.4, 0.0], [0.0, 0.4]], (1, 0)),
        ([[0.4, 0.4], [0.6, 1.4], [1.4, 2.6]], (0, 1)),
        ([[0.0, 0.0], [0.8, 0.0], [0.0, 0.8]], (0, 0)),
    ] {
        let bytes = edit_glb(&triangle_glb(), |_, bin| {
            for (point, vertex) in points.into_iter().zip(bin.chunks_exact_mut(12)) {
                for (lane, value) in vertex.chunks_exact_mut(4).zip(point) {
                    lane.copy_from_slice(&(value / 1000.0).to_le_bytes());
                }
            }
        });
        let asset = load_glb(
            &bytes,
            GltfOptions {
                space: GltfSpace::EngineScene,
                ..GltfOptions::default()
            },
        )
        .unwrap();
        let p = &asset.meshes()[0].primitives[0];
        assert_eq!(
            (p.collapsed_after_rounding(), p.reversed_after_rounding()),
            counts
        );
        assert_eq!(p.mesh.lods()[0].indices(), [0, 1, 2]);
    }
}
