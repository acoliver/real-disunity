use serde_json::Value;

use super::{GltfError, limits::Budget};

pub(super) const EXT: &str = "KHR_materials_variants";

pub(super) fn names(json: &Value, limit: usize) -> Result<Vec<String>, GltfError> {
    let Some(extension) = json
        .get("extensions")
        .and_then(|extensions| extensions.get(EXT))
    else {
        return Ok(Vec::new());
    };
    let variants = list(extension, "variants")?;
    Budget::new("variants", limit).try_collect(
        variants.len(),
        variants.iter().map(|variant| {
            variant
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| GltfError::invalid("variant name must be a string"))
        }),
    )
}

pub(super) fn mappings(
    extension: Option<&Value>,
    variant_count: usize,
    material_count: usize,
    budget: &mut Budget,
) -> Result<Vec<(usize, usize)>, GltfError> {
    let Some(extension) = extension else {
        return Ok(Vec::new());
    };
    let mappings = list(extension, "mappings")?;
    // Reserve once, even when the exporter emits one mapping per choice.
    let before = budget.remaining();
    for mapping in mappings {
        budget.charge(list(mapping, "variants")?.len())?;
    }
    let mut result = budget.capacity(before - budget.remaining())?;
    for mapping in mappings {
        let material = index(&mapping["material"], material_count, "material")?;
        for value in list(mapping, "variants")? {
            result.push((index(value, variant_count, "variants")?, material));
        }
    }
    result.sort_unstable();
    if result.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(GltfError::invalid("duplicate variant binding"));
    }
    Ok(result)
}

fn list<'a>(record: &'a Value, field: &str) -> Result<&'a [Value], GltfError> {
    record
        .get(field)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .filter(|values| !values.is_empty())
        .ok_or_else(|| GltfError::Invalid(format!("{EXT} {field} must be a nonempty array")))
}

fn index(value: &Value, bound: usize, field: &str) -> Result<usize, GltfError> {
    value
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .filter(|&value| value < bound)
        .ok_or_else(|| {
            GltfError::Invalid(format!("{EXT} {field} index is invalid or out of range"))
        })
}
