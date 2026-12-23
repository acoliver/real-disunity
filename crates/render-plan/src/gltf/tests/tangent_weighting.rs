use glam::{DVec2, DVec3};
use serde_json::json;

use super::{hardening::edit_glb, stock_and_tangents::textured, *};

#[test]
fn shared_tangent_weights_compatible_faces_by_area() {
    let positions = [
        DVec3::ZERO,
        DVec3::X,
        DVec3::new(1., 1., 0.),
        DVec3::new(-1., 1., 0.),
    ];
    let uvs = [[0_u16, 0], [65535, 0], [65535, 65535], [0, 60000]];
    let source = edit_glb(
        &textured(&json!({"normalTexture":{"index":0}})),
        |doc, bin| {
            doc["accessors"][0]["min"] = json!([-1, 0, 0]);
            for (dst, value) in bin[..48]
                .chunks_exact_mut(4)
                .zip(positions.iter().flat_map(|p| p.as_vec3().to_array()))
            {
                dst.copy_from_slice(&value.to_le_bytes());
            }
            for (dst, value) in bin[96..112]
                .chunks_exact_mut(2)
                .zip(uvs.into_iter().flatten())
            {
                dst.copy_from_slice(&value.to_le_bytes());
            }
        },
    );
    let uv = uvs.map(|v| DVec2::from_array(v.map(|c| f64::from(c) / 65535.0)));
    let [(first, first_area), (second, second_area)] = [[0, 1, 2], [0, 2, 3]].map(|[i, j, k]| {
        let (edge1, edge2) = (positions[j] - positions[i], positions[k] - positions[i]);
        let (duv1, duv2) = (uv[j] - uv[i], uv[k] - uv[i]);
        let tangent = ((edge1 * duv2.y - edge2 * duv1.y) / duv1.perp_dot(duv2)).normalize();
        (tangent, edge1.cross(edge2).length() / 2.0)
    });
    let expected = (first_area * first + second_area * second).normalize();
    let plain = (first + second).normalize();
    assert!((expected - plain).length() > 0.001);

    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    let lod = &asset.meshes()[0].primitives[0].mesh.lods()[0];
    let shared = lod.indices()[0];
    assert_eq!(shared, lod.indices()[3]);
    let [x, y, z, sign] = lod.vertices()[shared as usize].tangent_micro.unwrap();
    let got = glam::I64Vec3::new(x, y, z).as_dvec3() / 1_000_000.0;
    assert!(
        (got - expected).length() < 0.000_002,
        "{got:?} versus {expected:?}"
    );
    assert_eq!(sign, -1_000_000);
}

#[test]
fn generated_tangent_keeps_extreme_position_delta() {
    for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
        for sign in [1, -1] {
            let source = extreme_tangent_glb(sign < 0);
            let asset = load_glb(
                &source,
                GltfOptions {
                    space,
                    ..GltfOptions::default()
                },
            )
            .unwrap();
            let primitive = &asset.meshes()[0].primitives[0];
            assert!(primitive.tangents_generated());
            assert_extreme_tangent(primitive.mesh(), sign);
        }
    }
}

#[test]
fn regenerated_tangent_keeps_extreme_position_delta() {
    use super::stock_and_tangents::with_tangents;

    for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
        for sign in [1, -1] {
            let source = with_tangents(&extreme_tangent_glb(sign < 0), [0., 1., 0., 1.]);
            let asset = load_glb(
                &source,
                GltfOptions {
                    space,
                    ..GltfOptions::default()
                },
            )
            .unwrap();
            let (_, primitive, material) = asset.instances().next().unwrap();
            assert!(!primitive.tangents_generated());
            let mut edited = material.clone();
            edited.normal.as_mut().unwrap().tex_coord = 1;
            let (mesh, _, losses) = primitive
                .clone()
                .into_stock_with_losses(&edited, asset.white_texture)
                .unwrap();
            assert_eq!(losses, [StockLoss::RegeneratedTangents]);
            assert_extreme_tangent(&mesh, sign);
        }
    }
}

fn assert_extreme_tangent(mesh: &crate::SceneMesh, sign: i64) {
    let lod = &mesh.lods()[0];
    for &index in lod.indices() {
        assert_eq!(
            lod.vertices()[index as usize].tangent_micro,
            Some([sign * 1_000_000, 0, 0, sign * 1_000_000])
        );
    }
}

fn extreme_tangent_glb(swapped: bool) -> Vec<u8> {
    let large = 4_503_599_627_370_496.0_f32; // 2^52
    edit_glb(
        &textured(&json!({"normalTexture":{"index":0}})),
        |doc, bin| {
            doc["accessors"][0]["max"] = json!([large, large, 0]);
            doc["accessors"][5]["count"] = json!(3);
            doc["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_1"] = json!(2);
            let positions = [[large, large, 0.0], [0.0; 3], [0.125, 0.0, 0.0], [0.0; 3]];
            for (dst, value) in bin[..48]
                .chunks_exact_mut(4)
                .zip(positions.into_iter().flatten())
            {
                dst.copy_from_slice(&value.to_le_bytes());
            }
            let mut uv = [[0_u16, 0], [0, 65535], [65535, 65535]];
            if swapped {
                uv.swap(1, 2);
            }
            for (dst, value) in bin[96..108]
                .chunks_exact_mut(2)
                .zip(uv.into_iter().flatten())
            {
                dst.copy_from_slice(&value.to_le_bytes());
            }
        },
    )
}
