use gltf::json::{
    Path, Root,
    mesh::{Mode, Primitive, Semantic},
    validation::{Checked, Validate},
};
use serde::Deserialize;

use super::{GltfError, GltfLimits, limits::Budget};

pub(super) fn validate(root: &Root, limits: GltfLimits) -> Result<(), GltfError> {
    macro_rules! tables {
        ($($field:ident => $name:literal),* $(,)?) => {$({
            for (index, record) in root.$field.iter().enumerate() {
                check(root, record, || Path::new().field($name).index(index))?;
            }
        })*};
    }
    check(root, &root.asset, || Path::new().field("asset"))?;
    validate_version(&root.asset)?;
    validate_sources(root)?;
    tables!(accessors => "accessors", buffers => "buffers", buffer_views => "bufferViews",
        cameras => "cameras", images => "images", materials => "materials", nodes => "nodes",
        samplers => "samplers", scenes => "scenes", textures => "textures");
    validate_meshes(root, limits.max_accessors)
}

/// Runs on the raw JSON before the shape checks, so a document that names an
/// unsupported version or an unsupported image MIME type reports that error
/// even when its shape is otherwise acceptable.
pub(super) fn preflight(json: &serde_json::Value) -> Result<(), GltfError> {
    let version = json
        .get("asset")
        .and_then(|asset| asset.get("version"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("2.0");
    let supported = version.strip_prefix("2.").is_some_and(|minor| {
        !minor.is_empty() && minor.bytes().all(|digit| digit.is_ascii_digit())
    });
    let min_version = json
        .get("asset")
        .and_then(|asset| asset.get("minVersion"))
        .and_then(serde_json::Value::as_str);
    if !supported || min_version.is_some_and(|min| min != "2.0") {
        return Err(GltfError::unsupported(
            "glTF version or minimum version incompatible with 2.0",
        ));
    }
    if let Some(images) = json.get("images").and_then(serde_json::Value::as_array) {
        for (index, image) in images.iter().enumerate() {
            let source = image.get("bufferView").is_some();
            let uri = image.get("uri").is_some();
            let mime = image.get("mimeType").and_then(serde_json::Value::as_str);
            if source && !uri {
                match mime {
                    Some("image/png") | Some("image/jpeg") => {}
                    Some("image/ktx2") => {
                        return Err(GltfError::unsupported("KTX2 images"));
                    }
                    Some(mime) => {
                        return Err(GltfError::Unsupported(format!("image type {mime}")));
                    }
                    None => {
                        return Err(GltfError::Invalid(format!(
                            "image {index} buffer view requires a MIME type"
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

fn check(root: &Root, record: &impl Validate, path: impl Fn() -> Path) -> Result<(), GltfError> {
    let mut first = None;
    record.validate(root, path, &mut |path, error| {
        // Validate cannot break its callback; retain only the first error and stop at this record.
        first.get_or_insert_with(|| (path(), error));
    });
    match first {
        Some(issue) => Err(gltf::Error::Validation(vec![issue]).into()),
        None => Ok(()),
    }
}

fn validate_version(asset: &gltf::json::Asset) -> Result<(), GltfError> {
    let supported = asset.version.strip_prefix("2.").is_some_and(|minor| {
        !minor.is_empty() && minor.bytes().all(|digit| digit.is_ascii_digit())
    });
    if !supported || asset.min_version.as_deref().is_some_and(|min| min != "2.0") {
        return Err(GltfError::unsupported(
            "glTF version or minimum version incompatible with 2.0",
        ));
    }
    Ok(())
}

fn validate_sources(root: &Root) -> Result<(), GltfError> {
    for (index, image) in root.images.iter().enumerate() {
        match (&image.buffer_view, &image.uri, &image.mime_type) {
            (Some(_), None, None) => {
                return Err(GltfError::Invalid(format!(
                    "image {index} buffer view requires a MIME type"
                )));
            }
            (Some(_), None, Some(_)) => {}
            (None, Some(_), _) => return Err(GltfError::unsupported("URI images")),
            _ => {
                return Err(GltfError::Invalid(format!(
                    "image {index} must have exactly one image source"
                )));
            }
        }
    }
    for (index, texture) in root.textures.iter().enumerate() {
        if root.images.get(texture.source.value()).is_none() {
            return Err(GltfError::Invalid(format!(
                "texture source for texture {index} is missing or invalid"
            )));
        }
    }
    Ok(())
}

fn validate_meshes(root: &Root, limit: usize) -> Result<(), GltfError> {
    let mut positions = Budget::new("accessors", limit).capacity(root.accessors.len())?;
    positions.resize(root.accessors.len(), false);
    for (mesh_index, mesh) in root.meshes.iter().enumerate() {
        for (index, primitive) in mesh.primitives.iter().enumerate() {
            let path = || {
                Path::new()
                    .field("meshes")
                    .index(mesh_index)
                    .field("primitives")
                    .index(index)
            };
            // The upstream primitive hook clones POSITION bounds on every reference.
            check(root, &primitive.mode, || path().field("mode"))?;
            validate_primitive_features(primitive)?;
            for (semantic, accessor) in &primitive.attributes {
                check(root, semantic, || path().field("attributes"))?;
                if *semantic == Checked::Valid(Semantic::Positions) {
                    let index = accessor.value();
                    let invalid = || GltfError::invalid("invalid POSITION accessor reference");
                    let checked = positions.get_mut(index).ok_or_else(invalid)?;
                    if !*checked {
                        validate_bounds(root.accessors.get(index).ok_or_else(invalid)?, index)?;
                        *checked = true;
                    }
                }
            }
            if !primitive
                .attributes
                .contains_key(&Checked::Valid(Semantic::Positions))
            {
                return Err(GltfError::Missing("POSITION"));
            }
        }
    }
    Ok(())
}

fn validate_primitive_features(primitive: &Primitive) -> Result<(), GltfError> {
    if primitive.mode != Checked::Valid(Mode::Triangles) {
        return Err(GltfError::unsupported("non-triangle primitive mode"));
    }
    if primitive
        .targets
        .as_ref()
        .is_some_and(|targets| !targets.is_empty())
    {
        return Err(GltfError::unsupported("morph targets"));
    }
    if primitive.attributes.keys().any(|semantic| {
        matches!(
            semantic,
            Checked::Valid(Semantic::Joints(_) | Semantic::Weights(_))
        )
    }) {
        return Err(GltfError::unsupported("skin vertex attributes"));
    }
    Ok(())
}

fn validate_bounds(accessor: &gltf::json::Accessor, index: usize) -> Result<(), GltfError> {
    let bound = |name, value: Option<&serde_json::Value>| {
        value
            .and_then(|value| <[f32; 3]>::deserialize(value).ok())
            .filter(|v| v.iter().all(|n| n.is_finite()))
            .ok_or_else(|| {
                GltfError::Invalid(format!(
                    "POSITION accessor {index} has invalid {name} bounds"
                ))
            })
    };
    let min = bound("min", accessor.min.as_ref())?;
    let max = bound("max", accessor.max.as_ref())?;
    if min.into_iter().zip(max).any(|(min, max)| min > max) {
        return Err(GltfError::Invalid(format!(
            "POSITION accessor {index} min exceeds max"
        )));
    }
    Ok(())
}
