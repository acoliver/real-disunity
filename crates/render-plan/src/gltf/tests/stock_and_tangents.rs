use serde_json::{Value, json};

use super::{hardening::edit_glb, *};

fn textured(material: &Value) -> Vec<u8> {
    quad(
        5123,
        json!({"images":[{"mimeType":"image/png","bufferView":6}],
        "textures":[{"source":0}],"materials":[material]}),
        &png_fixture(),
    )
}

#[test]
fn mirrored_uv_corners_keep_separate_frames_and_streams() {
    let bytes = edit_glb(
        &textured(&json!({"normalTexture":{"index":0}})),
        |_, bin| {
            // Fold the second UV triangle onto the first without changing geometric winding.
            bin[108..112].copy_from_slice(&[255, 255, 0, 0]);
        },
    );
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let p = &asset.meshes()[0].primitives[0];
    let lod = &p.mesh.lods()[0];
    let idx: Vec<_> = lod.indices().iter().map(|&index| index as usize).collect();
    assert_eq!(lod.vertices().len(), 6);
    for tri in 0..2 {
        let sign = if tri == 0 { 1_000_000 } else { -1_000_000 };
        for &index in &idx[tri * 3..tri * 3 + 3] {
            assert_eq!(lod.vertices()[index].tangent_micro.unwrap()[3], sign);
        }
    }
    for (a, b) in [(idx[0], idx[3]), (idx[2], idx[4])] {
        assert_ne!(a, b);
        assert_eq!(
            p.positions[a].map(f32::to_bits),
            p.positions[b].map(f32::to_bits)
        );
        assert_eq!(
            lod.vertices()[a].texcoord_micro,
            lod.vertices()[b].texcoord_micro
        );
        let uv1 = p.uv_set(1).unwrap();
        assert_eq!(uv1[a].map(f32::to_bits), uv1[b].map(f32::to_bits));
        let colors = p.colors.as_ref().unwrap();
        assert_eq!(colors[a].map(f32::to_bits), colors[b].map(f32::to_bits));
    }
    let limits = GltfLimits {
        max_vertices: 5,
        ..GltfLimits::default()
    };
    let error = load_glb(
        &bytes,
        GltfOptions {
            limits,
            ..GltfOptions::default()
        },
    )
    .unwrap_err();
    assert!(matches!(
        error,
        GltfError::Limit {
            resource: "vertices",
            limit: 5
        }
    ));
}

#[test]
fn same_sign_corners_with_different_tangent_directions_split() {
    let bytes = edit_glb(
        &textured(&json!({"normalTexture":{"index":0}})),
        |_, bin| {
            bin[108..112].copy_from_slice(&[0, 0, 0, 128]);
        },
    );
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let lod = &asset.meshes()[0].primitives[0].mesh.lods()[0];
    let [a, b] = [0, 3].map(|i| lod.indices()[i] as usize);
    assert_ne!(a, b);
    let first = lod.vertices()[a].tangent_micro.unwrap();
    let second = lod.vertices()[b].tangent_micro.unwrap();
    assert_eq!(first, [1_000_000, 0, 0, 1_000_000]);
    assert!(second[1] < -700_000);
    assert_eq!(second[3], first[3]);
}

#[test]
fn higher_normal_uv_set_and_reflected_mapping_survive_stock_conversion() {
    let bytes = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"texCoord":2,"scale":[-1.0,1.0]}}}}));
    let bytes = edit_glb(&bytes, |doc, _| {
        doc["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_2"] = json!(2);
    });
    let mut parts = load_glb(&bytes, GltfOptions::default())
        .unwrap()
        .into_parts();
    let p = parts.meshes.pop().unwrap().primitives.pop().unwrap();
    assert_eq!(
        p.uv_set(2).unwrap()[1].map(f32::to_bits),
        [1.0, 0.0].map(f32::to_bits)
    );
    let (mesh, _) = p
        .into_stock(&parts.materials[0], parts.white_texture)
        .unwrap();
    assert_eq!(mesh.lods()[0].vertices()[1].texcoord_micro, [-1_000_000, 0]);
    assert_eq!(
        mesh.lods()[0].vertices()[1].tangent_micro,
        Some([-1_000_000, 0, 0, -1_000_000])
    );
}

#[test]
fn authored_negative_tangent_sign_survives_engine_rotation() {
    let bytes = edit_glb(&quad(5123, json!({}), &[]), |doc, bin| {
        let offset = bin.len();
        bin.extend(
            [0_f32, 1.0, 0.0, -1.0]
                .repeat(4)
                .into_iter()
                .flat_map(f32::to_le_bytes),
        );
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        doc["bufferViews"]
            .as_array_mut()
            .unwrap()
            .push(json!({"buffer":0,"byteOffset":offset,"byteLength":64}));
        doc["accessors"]
            .as_array_mut()
            .unwrap()
            .push(json!({"bufferView":6,"componentType":5126,"count":4,"type":"VEC4"}));
        doc["meshes"][0]["primitives"][0]["attributes"]["TANGENT"] = json!(6);
    });
    let asset = load_glb(
        &bytes,
        GltfOptions {
            space: GltfSpace::EngineScene,
            ..GltfOptions::default()
        },
    )
    .unwrap();
    assert_eq!(asset.space(), GltfSpace::EngineScene);
    let parts = asset.into_parts();
    assert_eq!(parts.nodes.len(), 2);
    let vertices = parts.meshes[0].primitives[0].mesh.lods()[0].vertices();
    assert!(
        vertices
            .iter()
            .all(|v| v.tangent_micro == Some([0, 0, 1_000_000, -1_000_000]))
    );
}

#[test]
fn shared_uv_transform_is_baked_into_owned_stock_mesh() {
    let mapping = json!({"index":0,"extensions":{"KHR_texture_transform":{
        "texCoord":1,"offset":[0.25,0.5],"scale":[2.0,3.0]}}});
    let bytes = textured(
        &json!({"pbrMetallicRoughness":{"baseColorTexture":mapping},"normalTexture":mapping}),
    );
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let mut parts = asset.into_parts();
    let primitive = parts.meshes.pop().unwrap().primitives.pop().unwrap();
    assert_eq!(
        primitive.mesh.lods()[0].vertices()[1].texcoord_micro,
        [1_000_000, 0]
    );
    let (mesh, material) = primitive
        .into_stock(&parts.materials[0], parts.white_texture)
        .unwrap();
    assert_eq!(
        mesh.lods()[0].vertices()[1].texcoord_micro,
        [250_000, 3_500_000]
    );
    assert!(material.normal().is_some());
}

#[test]
fn stock_conversion_names_conflicting_slot_and_keeps_raw_bindings() {
    for normal in [
        json!({"index":0,"texCoord":1}),
        json!({"index":0,"extensions":{
        "KHR_texture_transform":{"rotation":1.0}}}),
    ] {
        let bytes = textured(&json!({"name":"Conflict","normalTexture":normal,
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}));
        let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
        let (_, p, m) = asset.instances().next().unwrap();
        assert!(m.normal.is_some());
        let err = asset.validate_stock(p).unwrap_err();
        assert_eq!(err.material.as_deref(), Some("Conflict"));
        assert_eq!(err.slot, "normalTexture");
    }
}

#[test]
fn missing_uv_is_a_typed_load_error() {
    let bytes = textured(&json!({"name":"Missing UV","occlusionTexture":{"index":0,"texCoord":2}}));
    let error = load_glb(&bytes, GltfOptions::default()).unwrap_err();
    assert!(
        matches!(error, GltfError::Invalid(ref msg) if msg.contains("TEXCOORD_2") && msg.contains("occlusionTexture"))
    );
}

#[test]
fn legal_stock_range_mismatches_only_fail_conversion() {
    for (mat, field) in [
        (
            json!({"name":"Mask","alphaMode":"MASK","alphaCutoff":1.5}),
            "alphaCutoff",
        ),
        (
            json!({"name":"Negative","normalTexture":{"index":0,"scale":-0.5}}),
            "normalTexture.scale",
        ),
        (
            json!({"name":"Large","normalTexture":{"index":0,"scale":5.0}}),
            "normalTexture.scale",
        ),
    ] {
        let asset = load_glb(&textured(&mat), GltfOptions::default()).unwrap();
        let (_, p, raw) = asset.instances().next().unwrap();
        if field == "alphaCutoff" {
            assert_eq!(raw.alpha_mode, GltfAlphaMode::Mask { cutoff: 1.5 });
        } else {
            let scale: f32 = if mat["name"] == "Negative" { -0.5 } else { 5.0 };
            assert_eq!(raw.normal_scale.to_bits(), scale.to_bits());
        }
        let err = asset.validate_stock(p).unwrap_err();
        assert_eq!(err.material.as_deref(), mat["name"].as_str());
        assert_eq!(err.slot, field);
    }
}

#[test]
fn zero_effective_emission_does_not_bind_or_constrain_uvs() {
    for (factor, strength) in [([0, 0, 0], 1), ([1, 1, 1], 0)] {
        let bytes = textured(
            &json!({"emissiveFactor":factor,"emissiveTexture":{"index":0,"texCoord":1},
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0}},
            "extensions":{"KHR_materials_emissive_strength":{"emissiveStrength":strength}}}),
        );
        let mut parts = load_glb(&bytes, GltfOptions::default())
            .unwrap()
            .into_parts();
        let p = parts.meshes.pop().unwrap().primitives.pop().unwrap();
        let raw = &parts.materials[0];
        assert!(raw.emissive.is_some());
        let (_, stock) = p.into_stock(raw, parts.white_texture).unwrap();
        assert_eq!(stock.self_illumination(), None);
    }
}
