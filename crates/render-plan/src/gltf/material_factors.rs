use num_traits::ToPrimitive;
use serde_json::Value;

use super::{
    GltfAlphaMode, GltfError, GltfMaterial, GltfMaterialExtensions, GltfTextureTransform, shapes,
};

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
    scalar(&ext["KHR_materials_ior"], "ior", "ior", ior)?;
    let spec = &ext["KHR_materials_specular"];
    scalar(spec, "specularFactor", "specularFactor", unit)?;
    vector(spec, "specularColorFactor", 3, nonnegative)?;
    scalar(
        &ext["KHR_materials_transmission"],
        "transmissionFactor",
        "transmissionFactor",
        unit,
    )?;
    let volume = &ext["KHR_materials_volume"];
    scalar(volume, "thicknessFactor", "thicknessFactor", nonnegative)?;
    scalar(
        volume,
        "attenuationDistance",
        "attenuationDistance",
        positive_f32,
    )?;
    vector(volume, "attenuationColor", 3, unit)?;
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

fn positive_f32(n: f64) -> bool {
    // valid_number checks finiteness. A positive distance can still narrow to zero.
    n.to_f32().is_some_and(|value| value > 0.0)
}

fn ior(n: f64) -> bool {
    n.classify() == std::num::FpCategory::Zero || n >= 1.0
}

fn valid_number(n: f64, valid: impl Fn(f64) -> bool) -> bool {
    valid(n) && n.to_f32().is_some_and(f32::is_finite)
}

fn number(value: &Value, valid: impl Fn(f64) -> bool) -> bool {
    value.as_f64().is_some_and(|n| valid_number(n, valid))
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

pub(super) const RANGE_ERROR: &str = "factor must be finite as f32 and within its glTF range";

pub(super) fn validate_stock(raw: &GltfMaterial) -> Result<(), &'static str> {
    let p = &raw.precision;
    current_channels("baseColorFactor", p.base_color, raw.base_color_factor, unit)?;
    current_channels("emissiveFactor", p.emissive, raw.emissive_factor, unit)?;
    current(
        "metallicFactor",
        p.metallic.current(raw.metallic_factor),
        unit,
    )?;
    current(
        "roughnessFactor",
        p.roughness.current(raw.roughness_factor),
        unit,
    )?;
    current("normalTexture.scale", raw.normal_scale(), |_| true)?;
    current("occlusionTexture.strength", raw.occlusion_strength(), unit)?;
    current("emissiveStrength", raw.emissive_strength(), nonnegative)?;
    if let GltfAlphaMode::Mask { cutoff } = raw.alpha_mode {
        current("alphaCutoff", raw.mask_cutoff(cutoff), nonnegative)?;
    }
    validate_stock_extensions(raw)
}

pub(super) fn validate_stock_transform(
    transform: GltfTextureTransform,
) -> Result<(), &'static str> {
    for (field, values) in [
        ("offset", transform.offset.as_slice()),
        ("scale", transform.scale.as_slice()),
        ("rotation", std::slice::from_ref(&transform.rotation)),
    ] {
        if !values.iter().all(|value| value.is_finite()) {
            return Err(field);
        }
    }
    Ok(())
}

fn validate_stock_extensions(raw: &GltfMaterial) -> Result<(), &'static str> {
    let ext = &raw.extensions;
    let p = &raw.precision.extension;
    if let Some(value) = ext.ior {
        current("ior", p.ior.current(value), ior)?;
    }
    if let Some(specular) = &ext.specular {
        current("specularFactor", p.specular.current(specular.factor), unit)?;
        current_channels(
            "specularColorFactor",
            p.specular_color,
            specular.color,
            nonnegative,
        )?;
    }
    if let Some(transmission) = &ext.transmission {
        current(
            "transmissionFactor",
            p.transmission.current(transmission.factor),
            unit,
        )?;
    }
    if let Some(volume) = &ext.volume {
        current(
            "thicknessFactor",
            p.volume_thickness.current(volume.thickness_factor),
            nonnegative,
        )?;
        for channel in volume.attenuation_color {
            current("attenuationColor", f64::from(channel), unit)?;
        }
        if let Some(distance) = volume.attenuation_distance {
            current("attenuationDistance", f64::from(distance), positive_f32)?;
        }
    }
    if let Some(clearcoat) = &ext.clearcoat {
        current(
            "clearcoatFactor",
            p.clearcoat.current(clearcoat.factor),
            unit,
        )?;
    }
    if let Some(sheen) = &ext.sheen {
        current_channels("sheenColorFactor", p.sheen_color, sheen.color, unit)?;
    }
    Ok(())
}

fn current_channels<const N: usize>(
    field: &'static str,
    precision: [AuthoredFactor; N],
    values: [f32; N],
    valid: impl Fn(f64) -> bool,
) -> Result<(), &'static str> {
    for (value, precision) in values.into_iter().zip(precision) {
        current(field, precision.current(value), &valid)?;
    }
    Ok(())
}

fn current(
    field: &'static str,
    value: f64,
    valid: impl Fn(f64) -> bool,
) -> Result<(), &'static str> {
    valid_number(value, valid).then_some(()).ok_or(field)
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct StockPrecision<T> {
    pub base_color: [T; 4],
    pub metallic: T,
    pub roughness: T,
    pub mask_cutoff: T,
    pub normal_scale: T,
    pub occlusion: T,
    pub emissive: [T; 3],
    pub extension: ExtensionPrecision<T>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ExtensionPrecision<T> {
    pub emissive_strength: T,
    pub ior: T,
    pub specular: T,
    pub specular_color: [T; 3],
    pub transmission: T,
    pub volume_thickness: T,
    pub clearcoat: T,
    pub sheen_color: [T; 3],
}

#[derive(Clone, Copy, Debug)]
pub(super) struct AuthoredFactor {
    authored: f64,
    published: u32,
}

impl AuthoredFactor {
    pub(super) fn new(authored: Option<f64>, published: f32) -> Self {
        Self {
            authored: authored.unwrap_or_else(|| f64::from(published)),
            published: published.to_bits(),
        }
    }

    pub(super) fn current(self, value: f32) -> f64 {
        if value.to_bits() == self.published {
            self.authored
        } else {
            f64::from(value)
        }
    }
}

impl ExtensionPrecision<Option<f64>> {
    fn capture(ext: &Value) -> Self {
        let specular = &ext["KHR_materials_specular"];
        Self {
            emissive_strength: ext["KHR_materials_emissive_strength"]["emissiveStrength"].as_f64(),
            ior: ext["KHR_materials_ior"]["ior"].as_f64(),
            specular: specular["specularFactor"].as_f64(),
            specular_color: channels(&specular["specularColorFactor"]),
            transmission: ext["KHR_materials_transmission"]["transmissionFactor"].as_f64(),
            volume_thickness: ext["KHR_materials_volume"]["thicknessFactor"].as_f64(),
            clearcoat: ext["KHR_materials_clearcoat"]["clearcoatFactor"].as_f64(),
            sheen_color: channels(&ext["KHR_materials_sheen"]["sheenColorFactor"]),
        }
    }

    pub(super) fn publish(
        self,
        ext: &GltfMaterialExtensions,
    ) -> ExtensionPrecision<AuthoredFactor> {
        let pair = AuthoredFactor::new;
        let specular = ext.specular.as_ref();
        let sheen = ext.sheen.as_ref();
        ExtensionPrecision {
            emissive_strength: pair(self.emissive_strength, ext.emissive_strength.unwrap_or(1.0)),
            ior: pair(self.ior, ext.ior.unwrap_or(1.5)),
            specular: pair(self.specular, specular.map_or(1.0, |s| s.factor)),
            specular_color: std::array::from_fn(|i| {
                pair(self.specular_color[i], specular.map_or(1.0, |s| s.color[i]))
            }),
            transmission: pair(
                self.transmission,
                ext.transmission.as_ref().map_or(0.0, |t| t.factor),
            ),
            volume_thickness: pair(
                self.volume_thickness,
                ext.volume
                    .as_ref()
                    .map_or(0.0, |volume| volume.thickness_factor),
            ),
            clearcoat: pair(
                self.clearcoat,
                ext.clearcoat.as_ref().map_or(0.0, |c| c.factor),
            ),
            sheen_color: std::array::from_fn(|i| {
                pair(self.sheen_color[i], sheen.map_or(0.0, |s| s.color[i]))
            }),
        }
    }
}

fn channels<const N: usize>(value: &Value) -> [Option<f64>; N] {
    std::array::from_fn(|i| value.get(i).and_then(Value::as_f64))
}

/// Captures validated factors before the cutoff rewrite and the f32 typed parse.
pub(super) fn capture_precision(json: &Value) -> Vec<StockPrecision<Option<f64>>> {
    json["materials"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|material| {
            let pbr = &material["pbrMetallicRoughness"];
            StockPrecision {
                base_color: channels(&pbr["baseColorFactor"]),
                metallic: pbr["metallicFactor"].as_f64(),
                roughness: pbr["roughnessFactor"].as_f64(),
                mask_cutoff: material["alphaCutoff"].as_f64(),
                normal_scale: material["normalTexture"]["scale"].as_f64(),
                occlusion: material["occlusionTexture"]["strength"].as_f64(),
                emissive: channels(&material["emissiveFactor"]),
                extension: ExtensionPrecision::capture(&material["extensions"]),
            }
        })
        .collect()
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
