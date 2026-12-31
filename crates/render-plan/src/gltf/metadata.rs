use serde_json::Value;

use super::GltfError;

pub(super) fn preflight(doc: &Value) -> Result<(), GltfError> {
    References(doc).validate()
}

fn records(value: &Value) -> &[Value] {
    // The typed deserializer reports malformed table shapes.
    value.as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn strip_extras(value: &mut Value) {
    match value {
        Value::Object(map) => map.retain(|key, value| {
            if key == "extras" {
                return false;
            }
            strip_extras(value);
            true
        }),
        Value::Array(items) => items.iter_mut().for_each(strip_extras),
        _ => {}
    }
}

pub(super) fn strip_custom_attributes(doc: &mut Value) {
    let Some(meshes) = doc.get_mut("meshes").and_then(Value::as_array_mut) else {
        return;
    };
    for mesh in meshes {
        let Some(primitives) = mesh.get_mut("primitives").and_then(Value::as_array_mut) else {
            continue;
        };
        for primitive in primitives {
            if let Some(attributes) = primitive
                .get_mut("attributes")
                .and_then(Value::as_object_mut)
            {
                attributes.retain(|name, _| !name.starts_with('_'));
            }
            if let Some(targets) = primitive.get_mut("targets").and_then(Value::as_array_mut) {
                for target in targets.iter_mut().filter_map(Value::as_object_mut) {
                    target.retain(|name, _| !name.starts_with('_'));
                }
            }
        }
    }
}

struct References<'a>(&'a Value);

impl References<'_> {
    fn index(&self, value: &Value, table: &str, field: &str) -> Result<(), GltfError> {
        check_index(value, records(&self.0[table]).len(), table, field)
    }

    fn fields(&self, record: &Value, fields: &[(&str, &str)]) -> Result<(), GltfError> {
        for &(field, table) in fields {
            if let Some(value) = record.get(field).filter(|value| !value.is_null()) {
                self.index(value, table, field)?;
            }
        }
        Ok(())
    }

    fn validate(&self) -> Result<(), GltfError> {
        let doc = self.0;
        self.fields(doc, &[("scene", "scenes")])?;
        for scene in records(&doc["scenes"]) {
            self.nodes(&scene["nodes"], "scene nodes")?;
        }
        for node in records(&doc["nodes"]) {
            self.fields(
                node,
                &[("mesh", "meshes"), ("camera", "cameras"), ("skin", "skins")],
            )?;
            self.nodes(&node["children"], "children")?;
        }
        for skin in records(&doc["skins"]) {
            self.fields(
                skin,
                &[("skeleton", "nodes"), ("inverseBindMatrices", "accessors")],
            )?;
            self.nodes(&skin["joints"], "joints")?;
        }
        for mesh in records(&doc["meshes"]) {
            for primitive in records(&mesh["primitives"]) {
                self.primitive(primitive)?;
            }
        }
        self.resources()?;
        for material in records(&doc["materials"]) {
            self.material(material)?;
        }
        for animation in records(&doc["animations"]) {
            self.animation(animation)?;
        }
        Ok(())
    }

    fn nodes(&self, values: &Value, field: &str) -> Result<(), GltfError> {
        for item in records(values) {
            self.index(item, "nodes", field)?;
        }
        Ok(())
    }

    fn primitive(&self, primitive: &Value) -> Result<(), GltfError> {
        self.fields(
            primitive,
            &[("indices", "accessors"), ("material", "materials")],
        )?;
        if let Some(attributes) = primitive["attributes"].as_object() {
            for (semantic, accessor) in attributes {
                self.index(accessor, "accessors", semantic)?;
            }
        }
        for target in records(&primitive["targets"]) {
            self.target(&primitive["attributes"], target)?;
        }
        Ok(())
    }

    // Check custom references before stripping them, and unknown semantics
    // before gltf-json silently drops fields outside its typed target record.
    fn target(&self, base: &Value, target: &Value) -> Result<(), GltfError> {
        let attributes = target
            .as_object()
            .ok_or_else(|| GltfError::invalid("invalid morph target"))?;
        let mut supported = false;
        for (semantic, accessor) in attributes {
            if !semantic.starts_with('_') {
                if !matches!(semantic.as_str(), "POSITION" | "NORMAL" | "TANGENT") {
                    return Err(GltfError::unsupported(
                        "morph targets with unsupported semantics",
                    ));
                }
                if base.get(semantic.as_str()).is_none() {
                    return Err(GltfError::invalid(
                        "morph target has no matching base attribute",
                    ));
                }
                supported = true;
            }
            self.index(accessor, "accessors", semantic)?;
        }
        if !supported {
            return Err(GltfError::invalid("empty morph target"));
        }
        Ok(())
    }

    fn resources(&self) -> Result<(), GltfError> {
        let doc = self.0;
        for view in records(&doc["bufferViews"]) {
            self.fields(view, &[("buffer", "buffers")])?;
        }
        for accessor in records(&doc["accessors"]) {
            self.fields(accessor, &[("bufferView", "bufferViews")])?;
            for field in ["indices", "values"] {
                self.fields(&accessor["sparse"][field], &[("bufferView", "bufferViews")])?;
            }
        }
        for image in records(&doc["images"]) {
            self.fields(image, &[("bufferView", "bufferViews")])?;
        }
        for texture in records(&doc["textures"]) {
            self.fields(texture, &[("source", "images"), ("sampler", "samplers")])?;
        }
        Ok(())
    }

    fn material(&self, material: &Value) -> Result<(), GltfError> {
        for &(key, slots) in super::shapes::TEXTURE_SLOTS {
            let record = super::shapes::material_record(material, key);
            for &slot in slots {
                if let Some(info) = record.get(slot).filter(|info| !info.is_null()) {
                    self.index(&info["index"], "textures", slot)?;
                }
            }
        }
        Ok(())
    }

    fn animation(&self, animation: &Value) -> Result<(), GltfError> {
        let samplers = records(&animation["samplers"]);
        for sampler in samplers {
            self.fields(sampler, &[("input", "accessors"), ("output", "accessors")])?;
        }
        for channel in records(&animation["channels"]) {
            check_index(
                &channel["sampler"],
                samplers.len(),
                "animation samplers",
                "sampler",
            )?;
            self.fields(&channel["target"], &[("node", "nodes")])?;
        }
        Ok(())
    }
}

fn check_index(value: &Value, count: usize, table: &str, field: &str) -> Result<(), GltfError> {
    if value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .is_some_and(|n| (n as usize) < count)
    {
        return Ok(());
    }
    let kind = if table == "accessors" {
        "accessor reference"
    } else {
        "reference"
    };
    Err(GltfError::Invalid(format!(
        "{field} {kind} is not an index into {table} ({count} records)"
    )))
}
