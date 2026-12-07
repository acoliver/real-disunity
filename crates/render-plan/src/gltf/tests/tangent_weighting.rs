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
    assert_eq!(sign, 1_000_000);
}
