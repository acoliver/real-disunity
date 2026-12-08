use serde_json::json;

use super::{hardening::edit_glb, *};
use glam::Vec3;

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

#[test]
fn millimetre_rounding_agrees_between_coordinate_spaces() {
    let bytes = edit_glb(&triangle_glb(), |_, bin| {
        let points = [[0.004_f32, 0., 0.], [0.0045, 0., 0.], [0.004, 0.001, 0.]];
        for (value, lane) in points.into_iter().flatten().zip(bin.chunks_exact_mut(4)) {
            lane.copy_from_slice(&value.to_le_bytes());
        }
    });
    for (space, expected) in [
        (GltfSpace::Authored, [[4, 0, 0], [4, 0, 0], [4, 1, 0]]),
        (GltfSpace::EngineScene, [[4, 0, 0], [4, 0, 0], [4, 0, 1]]),
    ] {
        let asset = load_glb(
            &bytes,
            GltfOptions {
                space,
                ..GltfOptions::default()
            },
        )
        .unwrap();
        let p = &asset.meshes()[0].primitives[0];
        assert_eq!(
            (p.collapsed_after_rounding(), p.reversed_after_rounding()),
            (1, 0),
            "{space:?}"
        );
        let owned = p.clone().into_mesh();
        let vertices = owned.lods()[0].vertices();
        assert_eq!(vertices, p.mesh().lods()[0].vertices());
        for (v, position) in vertices.iter().zip(expected) {
            assert_eq!(v.position_millimeters, position);
        }
    }
}

#[test]
fn flat_normals_ignore_tangent_payload_and_remap_all_streams() {
    use super::stock_and_tangents::{textured, with_tangents};

    let bytes = with_tangents(
        &textured(&json!({
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0,"texCoord":2}}
        })),
        [f32::NAN, 0., 0., 7.],
    );
    let colors = [
        [1, 2, 3, 4],
        [5, 6, 7, 8],
        [9, 10, 11, 12],
        [13, 14, 15, 16],
    ];
    let source = edit_glb(&bytes, |doc, bin| {
        let attributes = doc["meshes"][0]["primitives"][0]["attributes"]
            .as_object_mut()
            .unwrap();
        attributes.remove("NORMAL");
        attributes.insert("TEXCOORD_2".to_owned(), json!(2));
        bin[44..48].copy_from_slice(&1.0_f32.to_le_bytes());
        for (dst, rgba) in bin[128..144].chunks_exact_mut(4).zip(colors) {
            dst.copy_from_slice(&rgba);
        }
    });
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    let p = &asset.meshes()[0].primitives[0];
    let lod = &p.mesh().lods()[0];
    let positions = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 1.]];
    let uv0 = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
    let uv1 = [[0., 0.], [0., 1.], [1., 1.], [1., 0.]];
    assert_eq!(lod.indices(), [0, 1, 2, 3, 4, 5]);
    for (corner, source) in [0, 1, 2, 0, 2, 3].into_iter().enumerate() {
        let vertex = &lod.vertices()[corner];
        let normal = if corner < 3 {
            [0, 0, 1_000_000]
        } else {
            [577_350, -577_350, 577_350]
        };
        assert_eq!(vertex.normal_micro, normal);
        assert_eq!(vertex.tangent_micro, None);
        let (point, uv0, uv1): ([f32; 3], [f32; 2], [f32; 2]) =
            (positions[source], uv0[source], uv1[source]);
        assert_eq!(
            p.positions()[corner].map(f32::to_bits),
            point.map(f32::to_bits)
        );
        assert_eq!(
            vertex.position_millimeters,
            point.map(|v| if v == 0.0 { 0 } else { 1000 })
        );
        assert_eq!(
            vertex.texcoord_micro,
            uv0.map(|v| if v == 0.0 { 0 } else { 1_000_000 })
        );
        for (set, uv) in [uv0, uv1, uv0].into_iter().enumerate() {
            assert_eq!(
                p.uv_set(u32::try_from(set).unwrap()).unwrap()[corner].map(f32::to_bits),
                uv.map(f32::to_bits)
            );
        }
        assert_eq!(
            p.colors().unwrap()[corner].map(f32::to_bits),
            colors[source].map(|v| (f32::from(v) * 255.0_f32.recip()).to_bits())
        );
    }
    let bad_accessor = edit_glb(&source, |doc, _| {
        let tangent = usize::try_from(
            doc["meshes"][0]["primitives"][0]["attributes"]["TANGENT"]
                .as_u64()
                .unwrap(),
        )
        .unwrap();
        doc["accessors"][tangent]["count"] = json!(3);
    });
    assert!(
        matches!(load_glb(&bad_accessor, GltfOptions::default()), Err(GltfError::Invalid(reason)) if reason.contains("Tangents accessor"))
    );
}

#[test]
fn far_triangle_reversal_survives_narrowing_in_both_spaces() {
    // The reviewer's case: XY (0.00051, 0.00149), (100000000, 100000008),
    // (200000000, 200000016) metres. The packed edge differences cancel in
    // f64, which reads as collapsed; exact i128 arithmetic sees the reversal.
    // EngineScene packs (x, -z, y); Authored packs (x, y, z).
    let points = [
        [0.00051_f32, 0.00149, 0.0],
        [100_000_000.0, 100_000_008.0, 0.0],
        [200_000_000.0, 200_000_016.0, 0.0],
    ];
    for space in [GltfSpace::EngineScene, GltfSpace::Authored] {
        let bytes = edit_glb(&triangle_glb(), |_, bin| {
            for (vertex, point) in bin.chunks_exact_mut(12).zip(&points) {
                for (lane, value) in vertex.chunks_exact_mut(4).zip(point) {
                    lane.copy_from_slice(&value.to_le_bytes());
                }
            }
        });
        let asset = load_glb(
            &bytes,
            GltfOptions {
                space,
                ..GltfOptions::default()
            },
        )
        .unwrap();
        let p = &asset.meshes()[0].primitives[0];
        assert_eq!(
            (p.collapsed_after_rounding(), p.reversed_after_rounding()),
            (0, 1),
            "{space:?}"
        );
    }
}

#[test]
fn drifted_trs_quaternion_yields_an_orthonormal_basis() {
    // A quaternion of length 1 + 1e-4 is accepted with roundoff. The loader
    // normalizes it before building the basis, so the rotated axes stay unit
    // length and orthogonal instead of carrying the drift.
    let source = edit_glb(&triangle_glb(), |doc, _| {
        doc["nodes"][0]["rotation"] =
            json!([0.0, 0.0, 0.707_142_136_525_606_9, 0.707_142_136_525_607]);
    });
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    let local = asset.nodes()[0].local_transform;
    let x = local.x_axis.truncate();
    let y = local.y_axis.truncate();
    let z = local.z_axis.truncate();
    for axis in [x, y, z] {
        assert!((axis.length() - 1.0).abs() < 1e-6, "axis length {axis:?}");
    }
    assert!(x.dot(y).abs() < 1e-6, "x dot y {x:?} {y:?}");
    assert!(x.dot(z).abs() < 1e-6, "x dot z {x:?} {z:?}");
    assert!(y.dot(z).abs() < 1e-6, "y dot z {y:?} {z:?}");
    // The rotation about z by 90 degrees maps x to y.
    assert!((x - Vec3::Y).length() < 1e-6, "rotated x {x:?}");
}

#[test]
fn packed_cross_product_handles_positions_near_both_ends_of_the_lane() {
    let source = edit_glb(&quad(5123, json!({}), &[]), |doc, bin| {
        const EDGE: f32 = 9.0e15;
        doc["accessors"][0]["min"] = json!([-EDGE, -EDGE, 0]);
        doc["accessors"][0]["max"] = json!([EDGE, EDGE, 0]);
        let corners = [
            [-EDGE, 0., 0.],
            [EDGE, -EDGE, 0.],
            [EDGE, EDGE, 0.],
            [-EDGE, EDGE, 0.],
        ];
        for (dst, lane) in bin[..48]
            .chunks_exact_mut(4)
            .zip(corners.into_iter().flatten())
        {
            dst.copy_from_slice(&lane.to_le_bytes());
        }
    });
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    let primitive = &asset.meshes()[0].primitives[0];
    assert_eq!(primitive.collapsed_after_rounding(), 0);
    assert_eq!(primitive.reversed_after_rounding(), 0);
}

#[test]
fn stock_major_far_triangle_collapse_survives_source_cancellation() {
    let points = [
        [0.0_f32, 0.0004, 0.0],
        [1e14, 1e14, 0.0],
        [2e14, 2e14, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let base = super::stock_and_tangents::textured(&json!({}));
    let source = edit_glb(&base, |_, bin| {
        for (dst, lane) in bin.chunks_exact_mut(4).zip(points.into_iter().flatten()) {
            dst.copy_from_slice(&lane.to_le_bytes());
        }
    });
    for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
        let asset = load_glb(
            &source,
            GltfOptions {
                space,
                ..GltfOptions::default()
            },
        )
        .unwrap();
        let p = &asset.meshes()[0].primitives[0];
        assert_eq!(
            (p.collapsed_after_rounding(), p.reversed_after_rounding()),
            (1, 0)
        );
    }
}

#[test]
fn stock_major_default_limits_load_twenty_thousand_trs_nodes() {
    let nodes = vec![json!({"translation":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1]}); 20_000];
    let json = serde_json::to_vec(&json!({"asset":{"version":"2.0"},"nodes":nodes})).unwrap();
    let asset = load_glb(&glb(&json, &[]), GltfOptions::default()).unwrap();
    assert_eq!(asset.nodes().len(), 20_000);
    assert_eq!(asset.json_item_count(), 560_007);
}

#[test]
fn followup_flat_normals_keep_extreme_nondegenerate_triangles_in_both_spaces() {
    let extent = 2.0_f32.powi(52);
    let bytes = super::hardening::edit_glb(&triangle_glb(), |json, bin| {
        json["accessors"][0]["max"] = serde_json::json!([extent, extent, 0]);
        let points = [extent, extent, 0., 0., 0., 0., 0.125, 0., 0.];
        for (dst, value) in bin.chunks_exact_mut(4).zip(points) {
            dst.copy_from_slice(&value.to_le_bytes());
        }
    });
    for (space, normal) in [
        (GltfSpace::Authored, [0, 0, 1_000_000]),
        (GltfSpace::EngineScene, [0, -1_000_000, 0]),
    ] {
        let asset = load_glb(
            &bytes,
            GltfOptions {
                space,
                ..GltfOptions::default()
            },
        )
        .unwrap();
        let primitive = &asset.meshes()[0].primitives[0];
        assert_eq!(primitive.collapsed_after_rounding(), 0);
        assert_eq!(primitive.reversed_after_rounding(), 0);
        for vertex in primitive.mesh().lods()[0].vertices() {
            assert_eq!(vertex.normal_micro, normal);
        }
    }
}
