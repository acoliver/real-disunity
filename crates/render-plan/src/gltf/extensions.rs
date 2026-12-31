use gltf::{Document, Material};
use serde::Deserialize;

use super::{
    GltfError, GltfTextureBinding, GltfTextureTransform,
    images::Textures,
    materials::{bind, bind_info},
};

#[derive(Clone, Debug)]
pub struct GltfMaterialExtensions {
    pub emissive_strength: Option<f32>,
    pub ior: Option<f32>,
    pub specular: Option<GltfSpecular>,
    pub transmission: Option<GltfTransmission>,
    pub clearcoat: Option<GltfClearcoat>,
    pub sheen: Option<GltfSheen>,
    pub volume: Option<GltfVolume>,
    /// Names of additional material extensions whose shading effect stock cannot evaluate.
    pub unrecognized: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct GltfSpecular {
    pub factor: f32,
    pub color: [f32; 3],
    pub texture: Option<GltfTextureBinding>,
    pub color_texture: Option<GltfTextureBinding>,
}

#[derive(Clone, Debug)]
pub struct GltfTransmission {
    pub factor: f32,
    pub texture: Option<GltfTextureBinding>,
}

#[derive(Clone, Debug)]
pub struct GltfClearcoat {
    pub factor: f32,
    pub roughness: f32,
    pub texture: Option<GltfTextureBinding>,
    pub roughness_texture: Option<GltfTextureBinding>,
    pub normal_texture: Option<GltfTextureBinding>,
    pub normal_scale: f32,
}

#[derive(Clone, Debug)]
pub struct GltfSheen {
    pub color: [f32; 3],
    pub roughness: f32,
    pub color_texture: Option<GltfTextureBinding>,
    pub roughness_texture: Option<GltfTextureBinding>,
}

/// Authored volume parameters, independent of the mesh coordinate space.
#[derive(Clone, Debug)]
pub struct GltfVolume {
    /// A zero thickness describes a thin surface.
    pub thickness_factor: f32,
    /// The linear green channel multiplies `thickness_factor`.
    pub thickness_texture: Option<GltfTextureBinding>,
    pub attenuation_color: [f32; 3],
    /// `None` represents infinite attenuation distance.
    pub attenuation_distance: Option<f32>,
}

impl GltfMaterialExtensions {
    pub(super) fn bindings(&self) -> impl Iterator<Item = (&'static str, GltfTextureBinding)> {
        let spec = self.specular.as_ref();
        let transmission = self.transmission.as_ref();
        let coat = self.clearcoat.as_ref();
        let sheen = self.sheen.as_ref();
        let volume = self.volume.as_ref();
        [
            ("specularTexture", spec.and_then(|s| s.texture)),
            ("specularColorTexture", spec.and_then(|s| s.color_texture)),
            ("transmissionTexture", transmission.and_then(|t| t.texture)),
            ("clearcoatTexture", coat.and_then(|c| c.texture)),
            (
                "clearcoatRoughnessTexture",
                coat.and_then(|c| c.roughness_texture),
            ),
            (
                "clearcoatNormalTexture",
                coat.and_then(|c| c.normal_texture),
            ),
            ("sheenColorTexture", sheen.and_then(|s| s.color_texture)),
            (
                "sheenRoughnessTexture",
                sheen.and_then(|s| s.roughness_texture),
            ),
            ("thicknessTexture", volume.and_then(|v| v.thickness_texture)),
        ]
        .into_iter()
        .filter_map(|(slot, binding)| Some((slot, binding?)))
    }
}

pub(super) fn load(
    document: &Document,
    material: &Material<'_>,
    textures: &mut Textures<'_>,
) -> Result<GltfMaterialExtensions, GltfError> {
    let volume = read::<RawVolume>(material, "KHR_materials_volume")?;
    let specular = material
        .specular()
        .map(|s| {
            Ok::<_, GltfError>(GltfSpecular {
                factor: s.specular_factor(),
                color: s.specular_color_factor(),
                texture: bind_info(s.specular_texture(), textures, false)?,
                color_texture: bind_info(s.specular_color_texture(), textures, true)?,
            })
        })
        .transpose()?;
    let transmission = material
        .transmission()
        .map(|t| {
            Ok::<_, GltfError>(GltfTransmission {
                factor: t.transmission_factor(),
                texture: bind_info(t.transmission_texture(), textures, false)?,
            })
        })
        .transpose()?;
    let coat = read::<RawClearcoat>(material, "KHR_materials_clearcoat")?;
    let sheen = read::<RawSheen>(material, "KHR_materials_sheen")?;
    Ok(GltfMaterialExtensions {
        emissive_strength: material.emissive_strength(),
        ior: material.ior(),
        specular,
        transmission,
        clearcoat: coat.map(|c| c.resolve(document, textures)).transpose()?,
        sheen: sheen.map(|s| s.resolve(document, textures)).transpose()?,
        volume: volume.map(|v| v.resolve(document, textures)).transpose()?,
        unrecognized: material
            .extensions()
            .into_iter()
            .flat_map(|extensions| extensions.keys())
            .filter(|name| {
                !matches!(
                    name.as_str(),
                    "KHR_materials_clearcoat" | "KHR_materials_sheen" | "KHR_materials_volume"
                )
            })
            .cloned()
            .collect(),
    })
}

fn read<T: serde::de::DeserializeOwned>(
    material: &Material<'_>,
    name: &str,
) -> Result<Option<T>, GltfError> {
    material
        .extension_value(name)
        .map(|value| {
            serde_json::from_value(value.clone())
                .map_err(|e| GltfError::Invalid(format!("{name}: {e}")))
        })
        .transpose()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Binding {
    index: usize,
    #[serde(default)]
    tex_coord: u32,
    scale: Option<f32>,
    extensions: Option<BindingExtensions>,
}

#[derive(Deserialize)]
struct BindingExtensions {
    #[serde(rename = "KHR_texture_transform")]
    transform: Option<GltfTextureTransform>,
}

fn resolve(
    info: Option<Binding>,
    document: &Document,
    textures: &mut Textures<'_>,
    srgb: bool,
) -> Result<Option<GltfTextureBinding>, GltfError> {
    info.map(|v| {
        let texture = document.textures().nth(v.index).ok_or_else(|| {
            GltfError::Invalid(format!(
                "extension texture index {} is out of range",
                v.index
            ))
        })?;
        bind(
            &texture,
            v.tex_coord,
            v.extensions.and_then(|e| e.transform),
            textures,
            srgb,
        )
    })
    .transpose()
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawClearcoat {
    #[serde(rename = "clearcoatFactor")]
    factor: f32,
    #[serde(rename = "clearcoatRoughnessFactor")]
    roughness: f32,
    #[serde(rename = "clearcoatTexture")]
    texture: Option<Binding>,
    #[serde(rename = "clearcoatRoughnessTexture")]
    roughness_texture: Option<Binding>,
    #[serde(rename = "clearcoatNormalTexture")]
    normal_texture: Option<Binding>,
}

impl RawClearcoat {
    fn resolve(
        self,
        document: &Document,
        textures: &mut Textures<'_>,
    ) -> Result<GltfClearcoat, GltfError> {
        let normal_scale = self
            .normal_texture
            .as_ref()
            .and_then(|b| b.scale)
            .unwrap_or(1.0);
        Ok(GltfClearcoat {
            factor: self.factor,
            roughness: self.roughness,
            texture: resolve(self.texture, document, textures, false)?,
            roughness_texture: resolve(self.roughness_texture, document, textures, false)?,
            normal_texture: resolve(self.normal_texture, document, textures, false)?,
            normal_scale,
        })
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RawSheen {
    #[serde(rename = "sheenColorFactor")]
    color: [f32; 3],
    #[serde(rename = "sheenRoughnessFactor")]
    roughness: f32,
    #[serde(rename = "sheenColorTexture")]
    color_texture: Option<Binding>,
    #[serde(rename = "sheenRoughnessTexture")]
    roughness_texture: Option<Binding>,
}

impl RawSheen {
    fn resolve(
        self,
        document: &Document,
        textures: &mut Textures<'_>,
    ) -> Result<GltfSheen, GltfError> {
        Ok(GltfSheen {
            color: self.color,
            roughness: self.roughness,
            color_texture: resolve(self.color_texture, document, textures, true)?,
            roughness_texture: resolve(self.roughness_texture, document, textures, false)?,
        })
    }
}

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawVolume {
    thickness_factor: f32,
    thickness_texture: Option<Binding>,
    attenuation_color: [f32; 3],
    attenuation_distance: Option<f32>,
}

impl Default for RawVolume {
    fn default() -> Self {
        Self {
            thickness_factor: 0.0,
            thickness_texture: None,
            attenuation_color: [1.0; 3],
            attenuation_distance: None,
        }
    }
}

impl RawVolume {
    fn resolve(
        self,
        document: &Document,
        textures: &mut Textures<'_>,
    ) -> Result<GltfVolume, GltfError> {
        Ok(GltfVolume {
            thickness_factor: self.thickness_factor,
            thickness_texture: resolve(self.thickness_texture, document, textures, false)?,
            attenuation_color: self.attenuation_color,
            attenuation_distance: self.attenuation_distance,
        })
    }
}

pub(super) const QUANTIZATION: &str = "KHR_mesh_quantization";

pub(super) fn validate_required(root: &gltf::json::Root) -> Result<(), GltfError> {
    let mut bits = 0;
    for name in &root.extensions_required {
        let bit = 1
            << match name.as_str() {
                "KHR_texture_transform" => 0,
                "KHR_materials_clearcoat" => 1,
                "KHR_materials_sheen" => 2,
                "KHR_materials_emissive_strength" => 3,
                "KHR_materials_specular" => 4,
                "KHR_materials_ior" => 5,
                "KHR_materials_transmission" => 6,
                super::lights::EXT => 7,
                super::variants::EXT => 8,
                "EXT_mesh_gpu_instancing" => 9,
                QUANTIZATION => 10,
                "KHR_materials_volume" => 11,
                _ => return Err(GltfError::unsupported(name)),
            };
        if bits & bit != 0 {
            return Err(GltfError::Invalid(format!(
                "duplicate extensionsRequired name {name}"
            )));
        }
        bits |= bit;
    }
    if root
        .extensions_required
        .iter()
        .any(|name| name == QUANTIZATION)
        && !root.extensions_used.iter().any(|name| name == QUANTIZATION)
    {
        return Err(GltfError::invalid(
            "required KHR_mesh_quantization missing from extensionsUsed",
        ));
    }
    Ok(())
}
