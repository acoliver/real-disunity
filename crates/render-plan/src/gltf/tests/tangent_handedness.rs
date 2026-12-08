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
