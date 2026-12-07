use num_traits::ToPrimitive;
use serde_json::Value;

use super::{GltfError, shapes};

pub(super) fn validate(material: &Value) -> Result<(), GltfError> {
    let pbr = &material["pbrMetallicRoughness"];
    vector(pbr, "baseColorFactor", 4, unit)?;
    scalar(pbr, "metallicFactor", "metallicFactor", unit)?;
    scalar(pbr, "roughnessFactor", "roughnessFactor", unit)?;
    vector(material, "emissiveFactor", 3, unit)?;
    scalar(material, "alphaCutoff", "alphaCutoff", nonnegative)?;
    scalar(
        &material["normalTexture"],
        "scale",
        "normalTexture.scale",
        |_| true,
    )?;
    scalar(
        &material["occlusionTexture"],
        "strength",
        "occlusionTexture.strength",
        unit,
    )?;
    extensions(&material["extensions"])?;
    for &(key, slots) in shapes::TEXTURE_SLOTS {
        for &slot in slots {
            transform(
                &shapes::material_record(material, key)[slot]["extensions"]["KHR_texture_transform"],
            )?;
        }
    }
    Ok(())
}

fn extensions(ext: &Value) -> Result<(), GltfError> {
    scalar(
        &ext["KHR_materials_emissive_strength"],
        "emissiveStrength",
        "emissiveStrength",
        nonnegative,
    )?;
    scalar(&ext["KHR_materials_ior"], "ior", "ior", |n| {
        n.classify() == std::num::FpCategory::Zero || n >= 1.0
    })?;
    let spec = &ext["KHR_materials_specular"];
    scalar(spec, "specularFactor", "specularFactor", unit)?;
    vector(spec, "specularColorFactor", 3, nonnegative)?;
    scalar(
        &ext["KHR_materials_transmission"],
        "transmissionFactor",
        "transmissionFactor",
        unit,
    )?;
    let coat = &ext["KHR_materials_clearcoat"];
    scalar(coat, "clearcoatFactor", "clearcoatFactor", unit)?;
    scalar(
        coat,
        "clearcoatRoughnessFactor",
        "clearcoatRoughnessFactor",
        unit,
    )?;
    scalar(
        &coat["clearcoatNormalTexture"],
        "scale",
        "clearcoatNormalTexture.scale",
        |_| true,
    )?;
    let sheen = &ext["KHR_materials_sheen"];
    vector(sheen, "sheenColorFactor", 3, unit)?;
    scalar(sheen, "sheenRoughnessFactor", "sheenRoughnessFactor", unit)
}

fn transform(transform: &Value) -> Result<(), GltfError> {
    vector(transform, "offset", 2, |_| true)
        .and_then(|()| vector(transform, "scale", 2, |_| true))
        .and_then(|()| scalar(transform, "rotation", "rotation", |_| true))
        .map_err(|error| GltfError::Invalid(format!("KHR_texture_transform: {error}")))
}

fn unit(n: f64) -> bool {
    (0.0..=1.0).contains(&n)
}

fn nonnegative(n: f64) -> bool {
    n >= 0.0
}

fn number(value: &Value, valid: impl Fn(f64) -> bool) -> bool {
    value
        .as_f64()
        .is_some_and(|n| valid(n) && n.to_f32().is_some_and(f32::is_finite))
}

fn scalar(
    record: &Value,
    field: &str,
    name: &str,
    valid: impl Fn(f64) -> bool,
) -> Result<(), GltfError> {
    if record.get(field).is_some_and(|value| !number(value, valid)) {
        return Err(invalid(name));
    }
    Ok(())
}

fn vector(
    record: &Value,
    field: &str,
    len: usize,
    valid: impl Fn(f64) -> bool,
) -> Result<(), GltfError> {
    if let Some(value) = record.get(field)
        && !value.as_array().is_some_and(|items| {
            items.len() == len && items.iter().all(|item| number(item, &valid))
        })
    {
        return Err(invalid(field));
    }
    Ok(())
}

fn invalid(field: &str) -> GltfError {
    GltfError::Invalid(format!(
        "material factor {field} must be finite as f32 and within its glTF range"
    ))
}

/// Captures the mask and normal-scale factors as the exact f64 the JSON
/// parser produced, before `preserve_cutoff_boundaries` rewrites a boundary
/// value and before the typed parse narrows them to f32. The stock checks
/// compare these values, not the narrowed copies.
pub(super) fn capture_precision(json: &Value) -> Vec<super::materials::StockPrecision<f64>> {
    json.get("materials")
        .and_then(Value::as_array)
        .map(|materials| {
            materials
                .iter()
                .map(|material| super::materials::StockPrecision {
                    base_color_alpha: material
                        .get("pbrMetallicRoughness")
                        .and_then(|pbr| pbr.get("baseColorFactor"))
                        .and_then(|factor| factor.as_array())
                        .and_then(|factor| factor.get(3))
                        .and_then(Value::as_f64)
                        .unwrap_or(1.0),
                    mask_cutoff: material
                        .get("alphaCutoff")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.5),
                    normal_scale: material
                        .get("normalTexture")
                        .and_then(|normal| normal.get("scale"))
                        .and_then(Value::as_f64)
                        .unwrap_or(1.0),
                })
                .collect()
        })
        .unwrap_or_default()
}

// gltf-json deserializes alphaCutoff into f32. Preserve the boundaries that
// change coverage even when the source value rounds to exactly zero or one.
pub(super) fn preserve_cutoff_boundaries(doc: &mut Value) {
    let Some(materials) = doc.get_mut("materials").and_then(Value::as_array_mut) else {
        return;
    };
    for material in materials {
        let Some(value) = material.get_mut("alphaCutoff") else {
            continue;
        };
        let original = value.as_f64().expect("validated alphaCutoff");
        let narrowed = original.to_f32().expect("validated alphaCutoff");
        if original > 1.0 && narrowed.to_bits() == 1.0_f32.to_bits() {
            *value = Value::from(f64::from(1.0_f32.next_up()));
        } else if original > 0.0 && narrowed == 0.0 {
            *value = Value::from(f64::from(0.0_f32.next_up()));
        }
    }
}
