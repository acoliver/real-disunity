use serde_json::Value;

use super::{GltfError, GltfLimits, json_scan, nodes};

pub(super) fn validate(doc: &Value, limits: GltfLimits) -> Result<(), GltfError> {
    record(doc, "root")?;
    record(&doc["asset"], "asset")?;
    for (name, _) in json_scan::tables(limits) {
        for (index, item) in table(doc, name)?.iter().enumerate() {
            validate_entry(name, index, item)?;
        }
    }
    Ok(())
}

fn validate_entry(name: &str, index: usize, item: &Value) -> Result<(), GltfError> {
    if matches!(name, "nodes" | "meshes")
        && let Some(weights) = item.get("weights")
    {
        let valid = weights
            .as_array()
            .is_some_and(|values| values.iter().all(Value::is_number));
        if !valid {
            return Err(GltfError::invalid("morph weights must be a numeric array"));
        }
    }
    match name {
        "accessors" => {
            numeric(item, "componentType", &[5120, 5121, 5122, 5123, 5125, 5126])?;
            within_u32(item, "byteOffset", "accessor", index)?;
            within_u32(item, "count", "accessor", index)?;
            if let Some(sparse) = child(item, "sparse")? {
                sparse_fields(item, sparse, index)?;
            }
        }
        "buffers" => within_u32(item, "byteLength", "buffer", index)?,
        "bufferViews" => {
            numeric(item, "target", &[34962, 34963])?;
            within_u32(item, "byteOffset", "buffer view", index)?;
            within_u32(item, "byteLength", "buffer view", index)?;
        }
        "samplers" => {
            numeric(item, "magFilter", &[9728, 9729])?;
            numeric(item, "minFilter", &[9728, 9729, 9984, 9985, 9986, 9987])?;
            for field in ["wrapS", "wrapT"] {
                numeric(item, field, &[33071, 33648, 10497])?;
            }
        }
        "meshes" => primitives(item)?,
        "materials" => material(item)?,
        "nodes" => nodes::validate_transform(index, item)?,
        "cameras" => {
            child(item, "orthographic")?;
            child(item, "perspective")?;
        }
        "animations" => {
            table(item, "samplers")?;
            for channel in table(item, "channels")? {
                child(channel, "target")?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn sparse_fields(accessor: &Value, sparse: &Value, index: usize) -> Result<(), GltfError> {
    if accessor["bufferView"].is_null() && !accessor["byteOffset"].is_null() {
        return Err(GltfError::invalid(
            "sparse accessor offset requires a base view",
        ));
    }
    within_u32(sparse, "count", "sparse accessor", index)?;
    if let Some(indices) = child(sparse, "indices")? {
        within_u32(indices, "byteOffset", "sparse indices", index)?;
        numeric(indices, "componentType", &[5121, 5123, 5125])
            .map_err(|_| GltfError::invalid("invalid sparse index component type"))?;
    }
    if let Some(values) = child(sparse, "values")? {
        within_u32(values, "byteOffset", "sparse values", index)?;
    }
    Ok(())
}

fn primitives(mesh: &Value) -> Result<(), GltfError> {
    for p in table(mesh, "primitives")? {
        // Attribute semantics are arbitrary keys, not record field names.
        object(&p["attributes"], "attributes")?;
        if table(p, "targets")?.is_empty() && p.get("targets").is_some() {
            return Err(GltfError::invalid("empty morph target list"));
        }
        numeric(p, "mode", &[0, 1, 2, 3, 4, 5, 6])?;
    }
    Ok(())
}

pub(super) const TEXTURE_SLOTS: &[(&str, &[&str])] = &[
    (
        "",
        &["normalTexture", "occlusionTexture", "emissiveTexture"],
    ),
    (
        "pbrMetallicRoughness",
        &["baseColorTexture", "metallicRoughnessTexture"],
    ),
    (
        "KHR_materials_clearcoat",
        &[
            "clearcoatTexture",
            "clearcoatRoughnessTexture",
            "clearcoatNormalTexture",
        ],
    ),
    (
        "KHR_materials_sheen",
        &["sheenColorTexture", "sheenRoughnessTexture"],
    ),
    (
        "KHR_materials_specular",
        &["specularTexture", "specularColorTexture"],
    ),
    ("KHR_materials_transmission", &["transmissionTexture"]),
    ("KHR_materials_volume", &["thicknessTexture"]),
];

pub(super) fn material_record<'a>(material: &'a Value, key: &str) -> &'a Value {
    match key {
        "" => material,
        "pbrMetallicRoughness" => &material[key],
        _ => &material["extensions"][key],
    }
}

fn material(value: &Value) -> Result<(), GltfError> {
    child(value, "pbrMetallicRoughness")?;
    for &(key, slots) in TEXTURE_SLOTS {
        for &slot in slots {
            child(material_record(value, key), slot)?;
        }
    }
    validate_volume_texture(value)?;
    super::material_factors::validate(value)
}

fn validate_volume_texture(material: &Value) -> Result<(), GltfError> {
    let Some(info) = material["extensions"]["KHR_materials_volume"].get("thicknessTexture") else {
        return Ok(());
    };
    object(info, "thicknessTexture")?;
    for source in [info, &info["extensions"]["KHR_texture_transform"]] {
        if let Some(set) = source.get("texCoord")
            && set.as_u64().and_then(|n| u32::try_from(n).ok()).is_none()
        {
            return Err(GltfError::invalid(
                "thicknessTexture texCoord must be a u32",
            ));
        }
    }
    Ok(())
}

fn object(value: &Value, name: &str) -> Result<(), GltfError> {
    if !value.is_object() {
        return Err(GltfError::Invalid(format!("{name} must be a JSON object")));
    }
    Ok(())
}

fn record(value: &Value, name: &str) -> Result<(), GltfError> {
    object(value, name)?;
    if let Some(extensions) = value.get("extensions") {
        let map = extensions
            .as_object()
            .ok_or_else(|| GltfError::invalid("extensions must be a JSON object"))?;
        for (name, extension) in map {
            object(extension, name)?;
        }
    }
    Ok(())
}

fn child<'a>(record_value: &'a Value, name: &str) -> Result<Option<&'a Value>, GltfError> {
    let value = record_value.get(name).filter(|v| !v.is_null());
    if let Some(value) = value {
        record(value, name)?;
    }
    Ok(value)
}

fn table<'a>(parent: &'a Value, name: &str) -> Result<&'a [Value], GltfError> {
    let Some(value) = parent.get(name) else {
        return Ok(&[]);
    };
    let records = value
        .as_array()
        .ok_or_else(|| GltfError::Invalid(format!("{name} must be a JSON array")))?;
    for item in records {
        record(item, name)?;
    }
    Ok(records)
}

/// The `gltf` crate casts these 64-bit sizes to `usize`, which truncates on a
/// 32-bit target. A GLB cannot be longer than `u32::MAX`, so any larger
/// declaration is malformed and is rejected before that cast can run.
fn within_u32(record: &Value, field: &str, name: &str, index: usize) -> Result<(), GltfError> {
    if let Some(size) = record
        .get(field)
        .filter(|value| !value.is_null())
        .and_then(Value::as_u64)
        .filter(|size| *size > u64::from(u32::MAX))
    {
        return Err(GltfError::Invalid(format!(
            "{name} {index} {field} {size} exceeds u32::MAX"
        )));
    }
    Ok(())
}

fn numeric(record: &Value, field: &str, valid: &[u64]) -> Result<(), GltfError> {
    if let Some(value) = record.get(field).filter(|v| !v.is_null())
        && !value.as_u64().is_some_and(|n| valid.contains(&n))
    {
        return Err(GltfError::Invalid(format!(
            "{field} has invalid numeric enum value"
        )));
    }
    Ok(())
}
