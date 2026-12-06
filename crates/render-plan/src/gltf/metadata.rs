use serde_json::Value;

use super::{GltfError, GltfLimits, limits::check_limit};

pub(super) fn preflight(doc: &Value, limits: GltfLimits) -> Result<(), GltfError> {
    for (table, limit) in [
        ("nodes", limits.max_nodes),
        ("meshes", limits.max_meshes),
        ("accessors", limits.max_accessors),
        ("materials", limits.max_materials),
        ("images", limits.max_images),
        ("textures", limits.max_textures),
        ("buffers", limits.max_buffers),
        ("bufferViews", limits.max_buffer_views),
        ("samplers", limits.max_samplers),
        ("scenes", limits.max_scenes),
        ("cameras", limits.max_cameras),
        ("skins", limits.max_skins),
        ("animations", limits.max_animations),
    ] {
        check_limit(table, records(&doc[table]).len(), limit)?;
    }
    let mut primitives = super::limits::Budget::new("primitives", limits.max_primitives);
    for mesh in records(&doc["meshes"]) {
        primitives.charge(records(&mesh["primitives"]).len())?;
    }
    References(doc).validate()
}

fn records(value: &Value) -> &[Value] {
    // The typed deserializer reports malformed table shapes.
    value.as_array().map_or(&[], Vec::as_slice)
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
            self.fields(
                target,
                &[
                    ("POSITION", "accessors"),
                    ("NORMAL", "accessors"),
                    ("TANGENT", "accessors"),
                ],
            )?;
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
        let extensions = &material["extensions"];
        for (record, slots) in [
            (
                material,
                &["normalTexture", "occlusionTexture", "emissiveTexture"][..],
            ),
            (
                &material["pbrMetallicRoughness"],
                &["baseColorTexture", "metallicRoughnessTexture"],
            ),
            (
                &extensions["KHR_materials_clearcoat"],
                &[
                    "clearcoatTexture",
                    "clearcoatRoughnessTexture",
                    "clearcoatNormalTexture",
                ],
            ),
            (
                &extensions["KHR_materials_sheen"],
                &["sheenColorTexture", "sheenRoughnessTexture"],
            ),
            (
                &extensions["KHR_materials_specular"],
                &["specularTexture", "specularColorTexture"],
            ),
            (
                &extensions["KHR_materials_transmission"],
                &["transmissionTexture"],
            ),
        ] {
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
