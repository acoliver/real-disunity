use glam::{DVec3, I64Vec3};
use serde_json::json;

use super::{
    hardening::edit_glb,
    stock_and_tangents::{textured, with_tangents},
    *,
};

#[test]
fn quad_matches_authored_tangent() {
    assert_quad_frame_matches(false, -1.0);
}

#[test]
fn mirrored_quad_matches_authored_tangent() {
    assert_quad_frame_matches(true, 1.0);
}

fn assert_quad_frame_matches(mirror_v: bool, sign: f32) {
    let (authored, generated) = quad_pair(mirror_v, sign);
    for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
        let options = GltfOptions {
            space,
            ..GltfOptions::default()
        };
        let authored = load_glb(&authored, options).unwrap();
        let generated = load_glb(&generated, options).unwrap();
        let authored = &authored.meshes()[0].primitives[0];
        let generated = &generated.meshes()[0].primitives[0];
        assert!(!authored.tangents_generated());
        assert!(generated.tangents_generated());
        let a = authored.mesh().lods()[0].vertices();
        let g = generated.mesh().lods()[0].vertices();
        assert_eq!((a.len(), g.len()), (4, 4));
        for (a, g) in a.iter().zip(g) {
            let [ax, ay, az, aw] = a.tangent_micro.unwrap();
            let [gx, gy, gz, gw] = g.tangent_micro.unwrap();
            assert!((ax - gx).abs() <= 1 && (ay - gy).abs() <= 1 && (az - gz).abs() <= 1);
            assert_eq!(gw, aw, "generated W for {space:?}, mirror_v={mirror_v}");
        }
    }
}

fn quad_pair(mirror_v: bool, sign: f32) -> (Vec<u8>, Vec<u8>) {
    let quad = textured(&json!({"normalTexture":{"index":0}}));
    let quad = if mirror_v {
        edit_glb(&quad, |_, bin| {
            for uv in bin[96..112].chunks_exact_mut(4) {
                // V is UNORM16. Reflect it without changing the U direction.
                uv[2] = !uv[2];
                uv[3] = !uv[3];
            }
        })
    } else {
        quad
    };
    // The authored frame places +Y of the normal map along decreasing stored V.
    let authored = with_tangents(&quad, [1.0, 0.0, 0.0, sign]);
    let generated = edit_glb(&authored, |doc, _| {
        doc["meshes"][0]["primitives"][0]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("TANGENT")
            .unwrap();
    });
    (authored, generated)
}

#[test]
fn plain_and_v_mirrored_quads_map_the_decoded_normal() {
    for (mirror_v, sign) in [(false, -1.0), (true, 1.0)] {
        let (authored, generated) = quad_pair(mirror_v, sign);
        for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
            // T = +X and N = +Z in authored space. B is -Y for the plain
            // chart and +Y for the V mirror, so 0.6 B + 0.8 N is
            // (0, -0.6, 0.8) or (0, 0.6, 0.8). Engine space maps Y to +Z
            // and Z to -Y, giving (0, -0.8, -0.6) or (0, -0.8, 0.6).
            let v = if mirror_v { 0.6 } else { -0.6 };
            let expected = match space {
                GltfSpace::Authored => DVec3::new(0.0, v, 0.8),
                GltfSpace::EngineScene => DVec3::new(0.0, -0.8, v),
            };
            for (path, source) in [("authored", &authored), ("generated", &generated)] {
                assert_mapped_quad(source, space, mirror_v, path, expected);
            }
        }
    }
}

fn assert_mapped_quad(
    source: &[u8],
    space: GltfSpace,
    mirror_v: bool,
    path: &str,
    expected: DVec3,
) {
    let options = GltfOptions {
        space,
        ..GltfOptions::default()
    };
    let asset = load_glb(source, options).unwrap();
    let lod = &asset.meshes()[0].primitives[0].mesh().lods()[0];
    assert_eq!(lod.indices(), [0, 1, 2, 0, 2, 3]);
    assert_eq!(lod.vertices().len(), 4);
    for vertex in lod.vertices() {
        let [x, y, z, w] = vertex.tangent_micro.unwrap();
        let tangent = I64Vec3::new(x, y, z).as_dvec3() / 1_000_000.0;
        let normal = I64Vec3::from_array(vertex.normal_micro).as_dvec3() / 1_000_000.0;
        let bitangent = normal.cross(tangent) * (w.to_f64().unwrap() / 1_000_000.0);
        let sample = DVec3::new(0.0, 0.6, 0.8);
        let mapped = tangent * sample.x + bitangent * sample.y + normal * sample.z;
        assert_eq!(mapped, expected, "{space:?} {path} mirror_v={mirror_v}");
        let expected_w = if mirror_v { 1_000_000 } else { -1_000_000 };
        assert_eq!([x, y, z, w], [1_000_000, 0, 0, expected_w]);
    }
}
