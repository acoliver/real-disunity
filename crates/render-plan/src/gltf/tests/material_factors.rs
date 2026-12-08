use serde_json::Value;

use super::{hardening::edit_glb, *};

#[test]
fn rejects_invalid_core_material_factors() {
    for (material, field) in [
        (
            r#"{"pbrMetallicRoughness":{"baseColorFactor":[1,1,1,1.5]}}"#,
            "baseColorFactor",
        ),
        (
            r#"{"pbrMetallicRoughness":{"metallicFactor":-0.1}}"#,
            "metallicFactor",
        ),
        (
            r#"{"pbrMetallicRoughness":{"roughnessFactor":1e40}}"#,
            "roughnessFactor",
        ),
        (r#"{"emissiveFactor":[0,-0.1,1]}"#, "emissiveFactor"),
        (r#"{"emissiveFactor":[3,0,1]}"#, "emissiveFactor"),
        (r#"{"emissiveFactor":[0,1e40,1]}"#, "emissiveFactor"),
        (r#"{"alphaCutoff":-1}"#, "alphaCutoff"),
        (
            r#"{"normalTexture":{"index":0,"scale":1e40}}"#,
            "normalTexture.scale",
        ),
        (
            r#"{"occlusionTexture":{"index":0,"strength":2}}"#,
            "occlusionTexture.strength",
        ),
    ] {
        assert_factor_rejected(material, field);
    }
}

#[test]
fn rejects_invalid_extension_material_factors() {
    for (fields, field) in [
        (
            r#""KHR_materials_emissive_strength":{"emissiveStrength":-1}"#,
            "emissiveStrength",
        ),
        (r#""KHR_materials_ior":{"ior":0.5}"#, "ior"),
        (
            r#""KHR_materials_specular":{"specularFactor":1.1}"#,
            "specularFactor",
        ),
        (
            r#""KHR_materials_specular":{"specularColorFactor":[1,-0.1,1]}"#,
            "specularColorFactor",
        ),
        (
            r#""KHR_materials_transmission":{"transmissionFactor":-1}"#,
            "transmissionFactor",
        ),
        (
            r#""KHR_materials_clearcoat":{"clearcoatFactor":2}"#,
            "clearcoatFactor",
        ),
        (
            r#""KHR_materials_clearcoat":{"clearcoatRoughnessFactor":-1}"#,
            "clearcoatRoughnessFactor",
        ),
        (
            r#""KHR_materials_clearcoat":{"clearcoatNormalTexture":{"index":0,"scale":1e40}}"#,
            "clearcoatNormalTexture.scale",
        ),
        (
            r#""KHR_materials_sheen":{"sheenColorFactor":[0,-1,1]}"#,
            "sheenColorFactor",
        ),
        (
            r#""KHR_materials_sheen":{"sheenRoughnessFactor":1e40}"#,
            "sheenRoughnessFactor",
        ),
    ] {
        assert_factor_rejected(&format!(r#"{{"extensions":{{{fields}}}}}"#), field);
    }
    assert_factor_rejected(
        r#"{"normalTexture":{"index":0,"extensions":{"KHR_texture_transform":{"offset":[1e40,0]}}}}"#,
        "KHR_texture_transform",
    );
}

fn assert_factor_rejected(material: &str, field: &str) {
    let bytes = edit_glb(
        &hardening::textured_quad("image/png", &png_fixture()),
        |doc, _| {
            doc["materials"][0] = serde_json::from_str::<Value>(material).unwrap();
        },
    );
    let result = load_glb(&bytes, GltfOptions::default());
    assert!(
        matches!(&result, Err(GltfError::Invalid(reason)) if reason.contains(field)),
        "expected invalid {field}, got {:?}",
        result.err()
    );
}

#[test]
fn accepts_valid_factors_outside_the_unit_interval() {
    let material = serde_json::json!({
        "emissiveFactor":[1,0,0.5],"alphaMode":"MASK","alphaCutoff":2,
        "normalTexture":{"index":0,"scale":-1},
        "extensions":{
            "KHR_materials_emissive_strength":{"emissiveStrength":2},
            "KHR_materials_ior":{"ior":0},
            "KHR_materials_specular":{"specularColorFactor":[2,1,0]}
        }
    });
    let bytes = edit_glb(
        &hardening::textured_quad("image/png", &png_fixture()),
        |doc, _| {
            doc["materials"][0] = material;
        },
    );
    let asset = load_glb(&bytes, GltfOptions::default()).unwrap();
    let raw = &asset.materials()[0];
    assert_eq!(raw.alpha_mode, GltfAlphaMode::Mask { cutoff: 2.0 });
    assert_eq!(raw.normal_scale.to_bits(), (-1.0_f32).to_bits());
    assert_eq!(
        raw.emissive_factor.map(f32::to_bits),
        [1.0_f32, 0.0, 0.5].map(f32::to_bits)
    );
    assert_eq!(
        raw.effective_emissive().map(f64::to_bits),
        [2.0_f64, 0.0, 1.0].map(f64::to_bits)
    );
    assert_eq!(
        raw.extensions.ior.map(f32::to_bits),
        Some(0.0_f32.to_bits())
    );
    assert_eq!(
        raw.extensions
            .specular
            .as_ref()
            .unwrap()
            .color
            .map(f32::to_bits),
        [2.0_f32, 1.0, 0.0].map(f32::to_bits)
    );
}

#[test]
fn followup_edited_stock_factors_report_the_invalid_field() {
    use super::stock_and_tangents::{textured, with_tangents};

    type Edit = fn(&mut GltfMaterial, f32);
    let source = with_tangents(
        &textured(&serde_json::json!({
            "alphaMode":"MASK", "normalTexture":{"index":0}, "emissiveFactor":[1,1,1],
        })),
        [1., 0., 0., 1.],
    );
    let edits: [(&str, f32, Edit); 4] = [
        ("emissiveStrength", -1.0, |m, v| {
            m.extensions.emissive_strength = Some(v);
        }),
        ("alphaCutoff", -1.0, |m, v| {
            m.alpha_mode = GltfAlphaMode::Mask { cutoff: v }
        }),
        ("normalTexture.scale", -1.0, |m, v| m.normal_scale = v),
        ("ior", 0.5, |m, v| m.extensions.ior = Some(v)),
    ];
    for (slot, finite, edit) in edits {
        for value in [f32::NAN, finite] {
            let asset = load_glb(&source, GltfOptions::default()).unwrap();
            let (_, primitive, material) = asset.instances().next().unwrap();
            let mut edited = material.clone();
            edit(&mut edited, value);
            if slot == "normalTexture.scale" && value.is_finite() {
                // Finite negative normal scales are valid glTF: only strict stock rejects them.
                let (_, _, losses) = primitive
                    .clone()
                    .into_stock_with_losses(&edited, asset.white_texture)
                    .unwrap();
                assert!(losses.contains(&StockLoss::ClampedNormalScale));
            } else {
                let error = primitive
                    .clone()
                    .into_stock_with_losses(&edited, asset.white_texture)
                    .unwrap_err();
                assert_eq!(error.slot, slot, "{value}: {error}");
            }
            let error = primitive
                .clone()
                .into_stock(&edited, asset.white_texture)
                .unwrap_err();
            assert_eq!(error.slot, slot, "{value}: {error}");
            let mut parts = asset.into_parts();
            edit(&mut parts.materials[0], value);
            let error = parts.take_stock_primitive(0, 0).unwrap_err();
            assert_eq!(error.slot, slot, "{value}: {error}");
        }
    }
}

#[test]
fn edited_uv_transforms_report_nonfinite_fields_before_mapping() {
    use super::stock_and_tangents::{textured, with_tangents};
    use serde_json::json;

    let source = with_tangents(
        &textured(&json!({
            "pbrMetallicRoughness":{"baseColorTexture":{"index":0}},
            "normalTexture":{"index":0}
        })),
        [1., 0., 0., 1.],
    );
    let asset = load_glb(&source, GltfOptions::default()).unwrap();
    let (_, primitive, material) = asset.instances().next().unwrap();
    for number in [f32::NAN, f32::INFINITY] {
        for (field, transform) in [
            (
                "offset",
                GltfTextureTransform {
                    offset: [number, 0.0],
                    ..GltfTextureTransform::default()
                },
            ),
            (
                "scale",
                GltfTextureTransform {
                    scale: [1.0, number],
                    ..GltfTextureTransform::default()
                },
            ),
            (
                "rotation",
                GltfTextureTransform {
                    rotation: number,
                    ..GltfTextureTransform::default()
                },
            ),
        ] {
            for slot in ["baseColorTexture", "normalTexture"] {
                let mut edited = material.clone();
                let binding = if slot == "normalTexture" {
                    &mut edited.normal
                } else {
                    &mut edited.base_color
                };
                binding.as_mut().unwrap().transform = Some(transform);
                let strict = primitive
                    .clone()
                    .into_stock(&edited, asset.white_texture)
                    .unwrap_err();
                let lossy = primitive
                    .clone()
                    .into_stock_with_losses(&edited, asset.white_texture)
                    .unwrap_err();
                for error in [strict, lossy] {
                    assert_eq!(error.slot, slot, "{field}={number}: {error}");
                    assert!(error.reason.contains(field), "{field}={number}: {error}");
                }
            }
        }
    }
}
