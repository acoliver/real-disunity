use num_traits::ToPrimitive;
use serde_json::{Value, json};

use super::{hardening::edit_glb, *};

pub(super) fn textured(material: &Value) -> Vec<u8> {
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
    let primitive = &asset.meshes()[0].primitives[0];
    let lod = &primitive.mesh.lods()[0];
    let [a, b] = [0, 3].map(|i| lod.indices()[i] as usize);
    assert_ne!(a, b);
    let first = lod.vertices()[a].tangent_micro.unwrap();
    let second = lod.vertices()[b].tangent_micro.unwrap();
    assert_eq!(first, [1_000_000, 0, 0, 1_000_000]);
    assert!(second[1] < -700_000);
    assert_eq!(second[3], first[3]);
    // Both tangent components carry the split: the second frame's U axis
    // points away from +X, and the two frames differ by more than five
    // degrees so the predicate cannot merge them.
    assert!(second[0] > 0 && second[1] < 0, "second U axis {second:?}");
    let angle = ((first[0] * second[0] + first[1] * second[1]) as f64
        / ((first[0].pow(2) + first[1].pow(2)) as f64
            * (second[0].pow(2) + second[1].pow(2)) as f64)
            .sqrt())
    .clamp(-1.0, 1.0)
    .acos()
    .to_degrees();
    assert!(angle > 5.0, "split angle {angle} degrees");
    // Every duplicated stream is checked at the split: positions, both UV
    // sets and colours agree between the two frames of the seam vertex.
    for (x, y) in [(a, b)] {
        assert_eq!(
            primitive.positions[x].map(f32::to_bits),
            primitive.positions[y].map(f32::to_bits)
        );
        assert_eq!(
            lod.vertices()[x].texcoord_micro,
            lod.vertices()[y].texcoord_micro
        );
        let uv1 = primitive.uv_set(1).unwrap();
        assert_eq!(uv1[x].map(f32::to_bits), uv1[y].map(f32::to_bits));
        let colors = primitive.colors.as_ref().unwrap();
        assert_eq!(colors[x].map(f32::to_bits), colors[y].map(f32::to_bits));
    }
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
    let (mesh, _, losses) = p
        .into_stock_with_losses(&parts.materials[0], parts.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::GeneratedTangents]);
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
    assert_eq!(parts.nodes().len(), 2);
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
    let (mesh, material, losses) = primitive
        .into_stock_with_losses(&parts.materials[0], parts.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::GeneratedTangents]);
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
        let err: StockConversionError = p
            .clone()
            .into_stock_with_losses(m, asset.white_texture)
            .unwrap_err();
        assert_eq!(err.material.as_deref(), Some("Conflict"));
        assert_eq!(err.slot, "normalTexture");
        assert_eq!(
            err.reason,
            "UV set or transform differs from baseColorTexture"
        );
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

pub(super) fn with_tangents(bytes: &[u8], tangent: [f32; 4]) -> Vec<u8> {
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
    mesh_frames(&mesh)
}

fn generated_frames(bytes: &[u8]) -> Vec<Option<[i64; 4]>> {
    let asset = load_glb(bytes, GltfOptions::default()).unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    let (mesh, _, _) = primitive
        .clone()
        .into_stock_with_losses(material, asset.white_texture)
        .unwrap();
    mesh_frames(&mesh)
}

fn mesh_frames(mesh: &crate::SceneMesh) -> Vec<Option<[i64; 4]>> {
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
    assert_regenerated_stock_frames(&authored, &generated, [StockLoss::RegeneratedTangents]);
    // The quad is a unit XY chart. Invert R * diag(-2, 3) on mapped +U,
    // then normalize the result; the determinant is negative.
    let (sin, cos) = 0.7_f64.sin_cos();
    let (x, y) = (-cos / 2.0, -sin / 3.0);
    let norm = x.hypot(y);
    let expected = [x / norm, y / norm].map(|v| (v * 1_000_000.0).round().to_i64().unwrap());
    for actual in generated_frames(&generated) {
        let [x, y, z, w] = actual.unwrap();
        assert!((x - expected[0]).abs() <= 1);
        assert!((y - expected[1]).abs() <= 1);
        assert_eq!((z, w), (0, -1_000_000));
    }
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
    let frames = generated_frames(&source);
    assert_eq!(frames, generated_frames(&swapped));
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
    assert_eq!(parts.required_extensions(), ["KHR_materials_ior"]);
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
    let frames = |bytes: &[u8]| -> Vec<Option<[i64; 4]>> {
        let asset = load_glb(bytes, GltfOptions::default()).unwrap();
        let primitive = &asset.meshes()[0].primitives[0];
        let vertices = primitive.mesh.lods()[0].vertices();
        // Real files contain triangles whose UVs collapse to a point. The
        // generated frame for them stays an orthonormal fallback and passes
        // the shared quantized predicate like every other frame.
        for vertex in vertices {
            let tangent = vertex.tangent_micro.unwrap();
            assert!(crate::SceneVertex::tangent_frame_is_valid(
                vertex.normal_micro,
                tangent,
            ));
        }
        vertices.iter().map(|v| v.tangent_micro).collect()
    };
    assert_eq!(frames(&tiny), frames(&unit));
    assert_ne!(frames(&zero), frames(&unit));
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
        let authored = with_tangents(&generated, [0.6, 0.8, 0., -1.]);
        assert_regenerated_stock_frames(&authored, &generated, [StockLoss::RegeneratedTangents]);
    }
}

fn assert_regenerated_stock_frames(
    authored: &[u8],
    generated: &[u8],
    expected_losses: [StockLoss; 1],
) {
    let asset = load_glb(authored, GltfOptions::default()).unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    // The generated twin goes through the lossy path: its loader-generated
    // basis is reported, not refused.
    let generated_asset = load_glb(generated, GltfOptions::default()).unwrap();
    let (_, generated_primitive, generated_material) = generated_asset.instances().next().unwrap();
    let (mesh, _, _) = generated_primitive
        .clone()
        .into_stock_with_losses(generated_material, generated_asset.white_texture)
        .unwrap();
    let expected = mesh_frames(&mesh);
    assert_ne!(mesh_frames(&primitive.mesh), expected);
    assert_eq!(asset.validate_stock(primitive).unwrap_err().slot, "TANGENT");
    assert_eq!(asset.stock_primitive(0, 0).unwrap_err().slot, "TANGENT");
    assert_eq!(
        primitive
            .clone()
            .into_stock(material, asset.white_texture)
            .unwrap_err()
            .slot,
        "TANGENT"
    );
    let (mesh, _, losses) = primitive
        .clone()
        .into_stock_with_losses(material, asset.white_texture)
        .unwrap();
    assert_eq!(mesh_frames(&mesh), expected);
    assert_eq!(losses, expected_losses);
    let mut parts = asset.into_parts();
    assert_eq!(
        parts.take_stock_primitive(0, 0).unwrap_err().slot,
        "TANGENT"
    );
    assert_eq!(parts.meshes[0].primitives.len(), 1);
}

#[test]
fn quarter_turn_regenerates_and_mirrored_diagonal_scale_keeps_authored_tangents() {
    // Contract change: quarter turns no longer transform the authored basis
    // through TangentTransform. They regenerate, which strict rejects and
    // lossy reports, the same as any other rotation.
    let quarter = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"rotation":std::f32::consts::FRAC_PI_2,"scale":[2.0,2.0]}}}}));
    let authored = with_tangents(&quarter, [0., 1., 0., 1.]);
    assert_regenerated_stock_frames(&authored, &quarter, [StockLoss::RegeneratedTangents]);

    let mirror = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"scale":[-2.0,3.0]}}}}));
    let authored = with_tangents(&mirror, [0., 1., 0., 1.]);
    // A diagonal scale with a negative U factor has an inverse that is still
    // diagonal: the frame transforms instead of regenerating. The tangent
    // flips with the mirrored U and W follows the negative determinant.
    let asset = load_glb(&authored, GltfOptions::default()).unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    let (mesh, _, losses) = primitive
        .clone()
        .into_stock_with_losses(material, asset.white_texture)
        .unwrap();
    assert!(losses.is_empty(), "{losses:?}");
    assert_eq!(
        mesh_frames(&mesh),
        [Some([0, -1_000_000, 0, -1_000_000]); 4]
    );
}

#[test]
fn non_uniform_diagonal_scale_keeps_authored_tangents() {
    let diagonal = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"scale":[2.0,4.0]}}}}));
    let authored = with_tangents(&diagonal, [0., 1., 0., 1.]);
    assert_eq!(
        stock_tangents(&authored),
        [Some([0, 1_000_000, 0, 1_000_000]); 4]
    );
}

#[test]
fn offset_with_positive_uniform_scale_keeps_the_authored_basis() {
    let source = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"offset":[0.25,0.5],"scale":[2.0,2.0]}}}}));
    let authored = with_tangents(&source, [0., 1., 0., 1.]);
    assert_eq!(
        stock_tangents(&authored),
        [Some([0, 1_000_000, 0, 1_000_000]); 4]
    );
    let asset = load_glb(&authored, GltfOptions::default()).unwrap();
    asset
        .validate_stock(&asset.meshes()[0].primitives[0])
        .unwrap();
}

#[test]
fn colour_only_material_with_zero_uv_scale_converts_without_touching_tangents() {
    let source = textured(&json!({"pbrMetallicRoughness":{"baseColorTexture":{
        "index":0,"extensions":{"KHR_texture_transform":{"scale":[0.0,0.0]}}}}}));
    let authored = with_tangents(&source, [1., 0., 0., 1.]);
    let asset = load_glb(&authored, GltfOptions::default()).unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    let (mesh, stock) = asset.stock_primitive(0, 0).unwrap();
    assert!(stock.normal().is_none());
    assert_eq!(mesh_frames(&mesh), mesh_frames(&primitive.mesh));
    let (mesh, _, losses) = primitive
        .clone()
        .into_stock_with_losses(material, asset.white_texture)
        .unwrap();
    assert!(losses.is_empty(), "{losses:?}");
    assert_eq!(mesh_frames(&mesh), mesh_frames(&primitive.mesh));
}

#[test]
fn generated_tangents_are_rejected_in_strict_and_reported_in_lossy() {
    // The `textured` fixture has no authored TANGENT, so loading it generates
    // an area-weighted basis. Strict refuses a generated frame (item 2), and
    // lossy reports GeneratedTangents after the material losses.
    let source = textured(&json!({"normalTexture":{"index":0}}));
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    let primitive = &asset.meshes()[0].primitives[0];
    assert!(!primitive.authored_tangents);
    assert!(primitive.tangents_generated());
    assert_eq!(asset.validate_stock(primitive).unwrap_err().slot, "TANGENT");
    let mat = asset.material(primitive.material).unwrap();
    let (_, _, losses) = primitive
        .clone()
        .into_stock_with_losses(mat, asset.white_texture)
        .unwrap();
    assert_eq!(losses, [StockLoss::GeneratedTangents]);
}

#[test]
fn generated_frames_from_collapsed_uvs_pass_the_shared_predicate() {
    // Zero UV scale collapses every triangle's UV derivative; the fallback
    // frame stays valid and generated-tangent reporting still applies.
    let source = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"scale":[0.0,0.0]}}}}));
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    let primitive = &asset.meshes()[0].primitives[0];
    for vertex in primitive.mesh.lods()[0].vertices() {
        let tangent = vertex.tangent_micro.unwrap();
        assert!(crate::SceneVertex::tangent_frame_is_valid(
            vertex.normal_micro,
            tangent
        ));
    }
    assert!(primitive.tangents_generated());
}

#[test]
fn authored_frame_validation_uses_quantized_vertex_directions() {
    let base = quad(5123, json!({}), &[]);
    let bad_normal = edit_glb(&base, |_, bin| {
        bin[68..72].copy_from_slice(&0.000_000_4_f32.to_le_bytes());
    });
    for (bytes, vertex, reason) in [
        (bad_normal, 1, "NORMAL"),
        (
            edit_glb(&base, |_, bin| {
                bin[68..72].copy_from_slice(&f32::NAN.to_le_bytes());
            }),
            1,
            "NORMAL",
        ),
        (
            with_tangents(&base, [f32::INFINITY, 0.0, 0.0, 1.0]),
            0,
            "TANGENT",
        ),
        (
            with_tangents(&base, [1.0, 0.0, 0.0, 0.999_999_9]),
            0,
            "TANGENT",
        ),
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
fn v_only_and_two_axis_mirrors_keep_authored_tangents() {
    for (scale, expected) in [
        ([2.0, -3.0], [0, 1_000_000, 0, -1_000_000]),
        ([-2.0, -3.0], [0, -1_000_000, 0, 1_000_000]),
    ] {
        let mirror = textured(&json!({"normalTexture":{"index":0,"extensions":{
            "KHR_texture_transform":{"scale":scale}}}}));
        let authored = with_tangents(&mirror, [0., 1., 0., 1.]);
        assert_eq!(stock_tangents(&authored), [Some(expected); 4]);
    }
}

#[test]
fn regenerated_tangent_budget_failure_keeps_the_loader_error() {
    let source = textured(&json!({"normalTexture":{"index":0,"extensions":{
        "KHR_texture_transform":{"rotation":0.7}}}}));
    let source = edit_glb(&source, |_, bin| {
        // Fold the second UV triangle onto the first.
        bin[108..112].copy_from_slice(&[255, 255, 0, 0]);
    });
    let source = with_tangents(&source, [1., 0., 0., 1.]);
    let asset = load_glb(
        &source,
        GltfOptions {
            limits: GltfLimits {
                max_vertices: 4,
                ..GltfLimits::default()
            },
            ..GltfOptions::default()
        },
    )
    .unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    let error = primitive
        .clone()
        .into_stock_with_losses(material, asset.white_texture)
        .unwrap_err();
    assert_eq!(error.slot, "normalTexture");
    let source = std::error::Error::source(&error).and_then(|e| e.downcast_ref::<GltfError>());
    assert!(matches!(
        source,
        Some(GltfError::Limit {
            resource: "vertices",
            limit: 4
        })
    ));
}

#[test]
fn distinct_source_vertices_at_a_tangent_split_keep_their_streams() {
    // Every duplicated stream carries a distinct value per source vertex,
    // so the split copies the right corner's position, both UV sets and
    // colour instead of an arbitrary one.
    let bytes = edit_glb(
        &textured(&json!({"normalTexture":{"index":0}})),
        |_, bin| {
            // Fold the second triangle's first UV corner onto the first
            // triangle's, mirroring the w lane so the frames split.
            bin[108..112].copy_from_slice(&[255, 255, 0, 0]);
        },
    );
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let p = &asset.meshes()[0].primitives[0];
    let lod = &p.mesh.lods()[0];
    let idx: Vec<_> = lod.indices().iter().map(|&index| index as usize).collect();
    assert_eq!(lod.vertices().len(), 6);
    // The seam vertex appears in both triangles with opposite handedness.
    let seam = [idx[0], idx[3]];
    assert_ne!(seam[0], seam[1]);
    for &i in &seam {
        let frame = lod.vertices()[i].tangent_micro.unwrap();
        assert!(frame[2].abs() <= 1_000_000);
    }
    assert_ne!(
        lod.vertices()[seam[0]].tangent_micro.unwrap()[3],
        lod.vertices()[seam[1]].tangent_micro.unwrap()[3]
    );
    // The duplicated streams agree between the two frames of the seam.
    for (a, b) in [(seam[0], seam[1])] {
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
}
