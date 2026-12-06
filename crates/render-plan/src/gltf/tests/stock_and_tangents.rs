use serde_json::{Value, json};

use super::{hardening::edit_glb, *};

fn textured(material: &Value) -> Vec<u8> {
    let bytes = quad(
        5123,
        json!({"images":[{"mimeType":"image/png","bufferView":6}],
        "textures":[{"source":0}],"materials":[material]}),
        &png_fixture(),
    );
    edit_glb(&bytes, |_, bin| bin[128..144].fill(255))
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
    let bytes = with_tangents(&quad(5123, json!({}), &[]), [0.0, 1.0, 0.0, -1.0]);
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

fn with_tangents(bytes: &[u8], tangent: [f32; 4]) -> Vec<u8> {
    edit_glb(bytes, |doc, bin| {
        let offset = bin.len();
        bin.extend(tangent.repeat(4).into_iter().flat_map(f32::to_le_bytes));
        doc["buffers"][0]["byteLength"] = json!(bin.len());
        let views = doc["bufferViews"].as_array_mut().unwrap();
        let view = views.len();
        views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":64}));
        let accessors = doc["accessors"].as_array_mut().unwrap();
        let accessor = accessors.len();
        accessors.push(json!({"bufferView":view,"componentType":5126,"count":4,"type":"VEC4"}));
        doc["meshes"][0]["primitives"][0]["attributes"]["TANGENT"] = json!(accessor);
    })
}

fn stock_tangents(bytes: &[u8]) -> Vec<Option<[i64; 4]>> {
    let asset = load_glb(bytes, GltfOptions::default()).unwrap();
    let (_, primitive, mat) = asset.instances().next().unwrap();
    let (mesh, _) = primitive
        .clone()
        .into_stock(mat, asset.white_texture)
        .unwrap();
    mesh.lods()[0]
        .vertices()
        .iter()
        .map(|v| v.tangent_micro)
        .collect()
}

#[test]
fn authored_and_generated_stock_frames_match_under_rotated_mirrors() {
    let generated = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"rotation":0.7,"scale":[-2.0,3.0]}}}}));
    let authored = with_tangents(&generated, [1., 0., 0., 1.]);
    assert_eq!(stock_tangents(&authored), stock_tangents(&generated));
}

#[test]
fn compatible_tangent_corners_contribute_independently_of_triangle_order() {
    let source = edit_glb(
        &textured(&json!({"normalTexture":{"index":0}})),
        |_, bin| {
            bin[110..112].copy_from_slice(&62_535_u16.to_le_bytes());
        },
    );
    let swapped = edit_glb(&source, |_, bin| bin[144..156].rotate_left(6));
    let frames = stock_tangents(&source);
    assert_eq!(frames, stock_tangents(&swapped));
    let y = frames[0].unwrap()[1];
    assert!(y < 0 && y > frames[3].unwrap()[1]);
}

#[test]
fn stock_rejects_active_extensions_whether_required_or_optional() {
    let source = textured(&json!({"extensions":{"KHR_materials_ior":{"ior":1.25}}}));
    let required = edit_glb(&source, |doc, _| {
        doc["extensionsUsed"] = json!(["KHR_materials_ior"]);
        doc["extensionsRequired"] = doc["extensionsUsed"].clone();
    });
    let asset = load_glb(&required, GltfOptions::default()).unwrap();
    let (_, p, mat) = asset.instances().next().unwrap();
    assert_eq!(
        asset.validate_stock(p).unwrap_err().slot,
        "KHR_materials_ior"
    );
    assert_eq!(
        p.clone()
            .into_stock(mat, asset.white_texture)
            .unwrap_err()
            .slot,
        "KHR_materials_ior"
    );
    let optional = load_glb(&source, GltfOptions::default()).unwrap();
    assert_eq!(
        optional
            .validate_stock(&optional.meshes()[0].primitives[0])
            .unwrap_err()
            .slot,
        "KHR_materials_ior"
    );
}

#[test]
fn stock_primitive_resolves_default_material_and_owns_only_the_converted_geometry() {
    let asset = load_glb(&triangle_glb(), GltfOptions::default()).unwrap();
    let (mesh, material) = asset.stock_primitive(0, 0).unwrap();
    assert_eq!(mesh.lods()[0].indices(), [0, 1, 2]);
    assert_eq!(material.albedo(), asset.white_texture.unwrap());
    assert_eq!(asset.meshes().len(), 1);
    assert!(asset.stock_primitive(1, 0).is_err());
    assert!(asset.stock_primitive(0, 1).is_err());
}

#[test]
fn lossy_conversion_reports_dropped_extensions_after_taking_asset_parts() {
    let source = textured(&json!({"extensions":{"KHR_materials_ior":{"ior":1.25},
        "KHR_materials_clearcoat":{"clearcoatFactor":1.0}}}));
    let source = edit_glb(&source, |doc, _| {
        doc["extensionsUsed"] = json!(["KHR_materials_ior", "KHR_materials_clearcoat"]);
        doc["extensionsRequired"] = json!(["KHR_materials_ior"]);
        doc["materials"].as_array_mut().unwrap().push(json!({}));
        let mut plain = doc["meshes"][0]["primitives"][0].clone();
        plain["material"] = json!(1);
        doc["meshes"][0]["primitives"]
            .as_array_mut()
            .unwrap()
            .push(plain);
    });
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    assert_eq!(asset.required_extensions(), ["KHR_materials_ior"]);
    assert!(asset.stock_primitive(0, 1).is_ok());
    let mut parts = asset.into_parts();
    let prim = parts.meshes[0].primitives.remove(0);
    let (_, _, dropped) = prim
        .into_stock_lossy(&parts.materials[0], parts.white_texture)
        .unwrap();
    assert_eq!(dropped, ["KHR_materials_clearcoat", "KHR_materials_ior"]);
}

#[test]
fn clearcoat_only_normal_uses_its_bound_uvs() {
    let bytes = textured(&json!({"extensions":{"KHR_materials_clearcoat":{
        "clearcoatFactor":1.0,"clearcoatNormalTexture":{"index":0,"texCoord":1}}}}));
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    assert!(
        asset.meshes()[0].primitives[0].mesh.lods()[0]
            .vertices()
            .iter()
            .all(|v| v.tangent_micro == Some([0, 1_000_000, 0, -1_000_000]))
    );
}

#[test]
fn tiny_uv_chart_retains_the_same_tangent_frame_as_a_unit_chart() {
    let unit = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"rotation":0.7}}}}));
    let tiny = edit_glb(&unit, |doc, _| {
        doc["materials"][0]["normalTexture"]["extensions"]["KHR_texture_transform"]["scale"] =
            json!([1e-25, 1e-25]);
    });
    let zero = edit_glb(&unit, |doc, _| {
        doc["materials"][0]["normalTexture"]["extensions"]["KHR_texture_transform"]["scale"] =
            json!([0, 0]);
    });
    let tangents = |bytes: &[u8]| {
        let asset = load_glb(bytes, GltfOptions::default()).unwrap();
        asset.meshes()[0].primitives[0].mesh.lods()[0]
            .vertices()
            .iter()
            .map(|v| v.tangent_micro)
            .collect::<Vec<_>>()
    };
    assert_eq!(tangents(&tiny), tangents(&unit));
    assert_ne!(tangents(&zero), tangents(&unit));
}

#[test]
fn stock_authored_tangents_regenerate_on_anisotropic_charts_and_uv_overrides() {
    let anisotropic = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"rotation":0.7,"scale":[2.0,3.0]}}}}));
    let anisotropic = edit_glb(&anisotropic, |_, bin| {
        bin[16..20].copy_from_slice(&3.0_f32.to_le_bytes());
        bin[28..32].copy_from_slice(&3.0_f32.to_le_bytes());
    });
    let override_set = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"texCoord":1}}}}));
    let override_set = edit_glb(&override_set, |_, bin| {
        bin[124..128].copy_from_slice(&[0, 255, 0, 0]);
    });
    for generated in [anisotropic, override_set] {
        let authored = with_tangents(&generated, [1., 0., 0., 1.]);
        assert_eq!(stock_tangents(&authored), stock_tangents(&generated));
    }
}

#[test]
fn strict_stock_refuses_each_visible_loss_and_lossy_names_its_slot() {
    let binding = json!({"index":0});
    for (material, sampler, white, expected) in [
        (
            json!({}),
            json!({}),
            false,
            StockLoss::VertexColors { slot: "COLOR_0" },
        ),
        (
            json!({"normalTexture":binding}),
            json!({"wrapS":33071}),
            true,
            StockLoss::Sampler {
                slot: "normalTexture",
            },
        ),
        (
            json!({"normalTexture":binding}),
            json!({"minFilter":9986}),
            true,
            StockLoss::Sampler {
                slot: "normalTexture",
            },
        ),
        (
            json!({"emissiveFactor":[0.5,0.5,0.5]}),
            json!({}),
            true,
            StockLoss::UntexturedEmission {
                slot: "emissiveFactor",
            },
        ),
        (
            json!({"emissiveFactor":[0.5,0.25,0.5],"emissiveTexture":binding}),
            json!({}),
            true,
            StockLoss::ColoredEmission {
                slot: "emissiveFactor",
            },
        ),
    ] {
        let bytes = edit_glb(&textured(&material), |doc, bin| {
            doc["samplers"] = json!([sampler]);
            doc["textures"][0]["sampler"] = json!(0);
            if !white {
                bin[128] = 128;
            }
        });
        let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
        let (_, p, mat) = asset.instances().next().unwrap();
        assert_eq!(asset.validate_stock(p).unwrap_err().slot, expected.slot());
        assert_eq!(
            asset.stock_primitive(0, 0).unwrap_err().slot,
            expected.slot()
        );
        assert_eq!(
            p.clone()
                .into_stock(mat, asset.white_texture)
                .unwrap_err()
                .slot,
            expected.slot()
        );
        let (_, _, losses) = p
            .clone()
            .into_stock_with_losses(mat, asset.white_texture)
            .unwrap();
        let mut expected_losses = vec![expected];
        if matches!(expected, StockLoss::ColoredEmission { .. }) {
            expected_losses.push(StockLoss::TexturedEmission {
                slot: "emissiveTexture",
            });
        }
        assert_eq!(losses, expected_losses);
        assert!(p.clone().into_stock_lossy(mat, asset.white_texture).is_ok());
    }
}

#[test]
fn consumes_primitive_with_its_own_default_or_explicit_material() {
    let bytes = edit_glb(
        &textured(&json!({"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}})),
        |doc, bin| {
            bin[128..144].fill(255);
            let mut default = doc["meshes"][0]["primitives"][0].clone();
            default.as_object_mut().unwrap().remove("material");
            doc["meshes"][0]["primitives"]
                .as_array_mut()
                .unwrap()
                .push(default);
        },
    );
    let mut parts = load_glb(&bytes, GltfOptions::default())
        .unwrap()
        .into_parts();
    let base = parts.materials[0].base_color.unwrap().texture;
    assert_ne!(Some(base), parts.white_texture);
    assert_eq!(
        parts.take_stock_primitive(0, 1).unwrap().1.albedo(),
        parts.white_texture.unwrap()
    );
    assert_eq!(parts.take_stock_primitive(0, 0).unwrap().1.albedo(), base);
    assert!(parts.take_stock_primitive(0, 0).is_err());
}

#[test]
fn duplicate_required_extensions_are_invalid() {
    let bytes = edit_glb(&triangle_glb(), |doc, _| {
        doc["extensionsUsed"] = json!(["KHR_texture_transform"]);
        doc["extensionsRequired"] = json!(["KHR_texture_transform", "KHR_texture_transform"]);
    });
    assert!(
        matches!(load_glb(&bytes, GltfOptions::default()), Err(GltfError::Invalid(message)) if message.contains("duplicate"))
    );
}

#[test]
fn active_emissive_texture_is_always_reported_as_a_stock_loss() {
    for (factor, texel, base) in [
        ([0.5, 0.5, 0.5], [255, 255, 255, 255], [1.0; 4]),
        ([1.0; 3], [255, 0, 0, 255], [1.0; 4]),
        ([1.0; 3], [255, 255, 255, 255], [0.5, 0.25, 1.0, 1.0]),
    ] {
        let material = json!({"emissiveFactor":factor,"emissiveTexture":{"index":0},
            "pbrMetallicRoughness":{"baseColorFactor":base}});
        let png = super::png_chunks::rgba(texel);
        let bytes = quad(
            5123,
            json!({"images":[{"mimeType":"image/png","bufferView":6}],
            "textures":[{"source":0}],"materials":[material]}),
            &png,
        );
        let bytes = edit_glb(&bytes, |_, bin| bin[128..144].fill(255));
        let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
        let (_, p, raw) = asset.instances().next().unwrap();
        assert_eq!(asset.validate_stock(p).unwrap_err().slot, "emissiveTexture");
        assert_eq!(
            asset.stock_primitive(0, 0).unwrap_err().slot,
            "emissiveTexture"
        );
        assert_eq!(
            p.clone()
                .into_stock(raw, asset.white_texture)
                .unwrap_err()
                .slot,
            "emissiveTexture"
        );
        let (_, _, losses) = p
            .clone()
            .into_stock_with_losses(raw, asset.white_texture)
            .unwrap();
        assert_eq!(
            losses,
            [StockLoss::TexturedEmission {
                slot: "emissiveTexture"
            }]
        );
    }
}

#[test]
fn stock_occlusion_at_zero_ignores_the_binding_and_its_uv_mapping() {
    let asset = load_glb(
        &textured(&json!({
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0}},
            "occlusionTexture":{"index":0,"texCoord":1,"strength":0.0}
        })),
        GltfOptions::default(),
    )
    .unwrap();
    assert!(asset.materials()[0].occlusion.is_some());
    let (_, stock) = asset.stock_primitive(0, 0).unwrap();
    assert_eq!(stock.ambient_occlusion(), None);
}

#[test]
fn stock_occlusion_at_one_passes_through() {
    let asset = load_glb(
        &textured(&json!({"occlusionTexture":{"index":0,"strength":1.0}})),
        GltfOptions::default(),
    )
    .unwrap();
    let (_, stock) = asset.stock_primitive(0, 0).unwrap();
    assert_eq!(
        stock.ambient_occlusion(),
        asset.materials()[0].occlusion.map(|b| b.texture)
    );
    assert_eq!(
        stock.features().unwrap().ambient_occlusion,
        crate::SceneAmbientOcclusion::UNOCCLUDED
    );
}

#[test]
fn intermediate_occlusion_strength_is_only_supported_lossily() {
    let asset = load_glb(
        &textured(&json!({"occlusionTexture":{"index":0,"strength":0.25}})),
        GltfOptions::default(),
    )
    .unwrap();
    assert_eq!(
        asset.stock_primitive(0, 0).unwrap_err().slot,
        "occlusionTexture.strength"
    );
    let (_, p, m) = asset.instances().next().unwrap();
    let (_, stock, losses) = p
        .clone()
        .into_stock_with_losses(m, asset.white_texture)
        .unwrap();
    assert_eq!(
        losses,
        [StockLoss::OcclusionStrength {
            slot: "occlusionTexture.strength"
        }]
    );
    assert_eq!(stock.ambient_occlusion(), m.occlusion.map(|b| b.texture));
    assert_eq!(
        stock.features().unwrap().ambient_occlusion,
        crate::SceneAmbientOcclusion::UNOCCLUDED
    );
}

#[test]
fn stock_accepts_extensions_with_no_shading_effect() {
    let source = textured(&json!({"extensions":{
        "KHR_materials_clearcoat":{"clearcoatRoughnessFactor":0.5,"clearcoatTexture":{"index":0}},
        "KHR_materials_emissive_strength":{"emissiveStrength":2.0},
        "KHR_materials_ior":{"ior":1.5},
        "KHR_materials_sheen":{"sheenRoughnessFactor":0.5,"sheenColorTexture":{"index":0}},
        "KHR_materials_specular":{},
        "KHR_materials_transmission":{"transmissionTexture":{"index":0}}
    }}));
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    asset.stock_primitive(0, 0).unwrap();
    let (_, p, m) = asset.instances().next().unwrap();
    let (_, _, losses) = p
        .clone()
        .into_stock_with_losses(m, asset.white_texture)
        .unwrap();
    assert!(losses.is_empty(), "{losses:?}");
}

#[test]
fn authored_frame_validation_uses_quantized_vertex_directions() {
    let base = quad(5123, json!({}), &[]);
    let bad_normal = edit_glb(&base, |_, bin| {
        bin[68..72].copy_from_slice(&0.000_000_4_f32.to_le_bytes());
    });
    for (bytes, vertex, reason) in [
        (bad_normal, 1, "NORMAL"),
        (with_tangents(&base, [0.0, 0.0, 0.0, 1.0]), 0, "TANGENT"),
        (
            with_tangents(&base, [0.000_000_4, 0.0, 1.0, 1.0]),
            0,
            "TANGENT",
        ),
    ] {
        for space in [GltfSpace::Authored, GltfSpace::EngineScene] {
            let options = GltfOptions {
                space,
                ..GltfOptions::default()
            };
            assert!(
                matches!(load_glb(&bytes, options), Err(GltfError::InvalidVertexFrame {
                mesh: 0, primitive: 0, vertex: actual, attribute,
            }) if actual == vertex && attribute == reason)
            );
        }
    }
}

#[test]
fn unrecognized_optional_material_extensions_are_reported_separately() {
    let bytes = textured(&json!({"extensions":{"VENDOR_alpha":{},"VENDOR_beta":{}}}));
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    let error = asset.validate_stock(primitive).unwrap_err();
    assert!(error.reason.contains("VENDOR_alpha"));
    let (_, _, losses) = primitive
        .clone()
        .into_stock_with_losses(material, asset.white_texture)
        .unwrap();
    let names: Vec<_> = losses
        .iter()
        .map(|loss| {
            let StockLoss::UnrecognizedExtension { index } = *loss else {
                panic!("unexpected loss {loss:?}");
            };
            material.extensions.unrecognized[index].as_str()
        })
        .collect();
    assert_eq!(names, ["VENDOR_alpha", "VENDOR_beta"]);
}
