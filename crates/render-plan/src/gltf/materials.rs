use glam::{Mat2, Vec2};
use gltf::{
    Document, Material,
    material::AlphaMode,
    texture::{Info, MagFilter, MinFilter, Texture, WrappingMode},
};
use serde::Deserialize;
use serde_json::Value;

use crate::TextureHandle;

use super::{
    GltfError,
    extensions::{self, GltfMaterialExtensions},
    images::Textures,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GltfAlphaMode {
    Opaque,
    /// Mask coverage test. A cutoff above one stays above one after narrowing.
    Mask {
        cutoff: f32,
    },
    Blend,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GltfTextureTransform {
    pub offset: [f32; 2],
    pub rotation: f32,
    pub scale: [f32; 2],
    pub tex_coord: Option<u32>,
}

impl Default for GltfTextureTransform {
    fn default() -> Self {
        Self {
            offset: [0.0; 2],
            rotation: 0.0,
            scale: [1.0; 2],
            tex_coord: None,
        }
    }
}

impl GltfTextureTransform {
    pub fn transform_uv(self, uv: Vec2) -> Vec2 {
        Vec2::from_array(self.offset) + self.linear() * uv
    }

    pub(super) fn linear(self) -> Mat2 {
        Mat2::from_angle(self.rotation) * Mat2::from_diagonal(Vec2::from_array(self.scale))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GltfSampler {
    pub mag_filter: Option<MagFilter>,
    pub min_filter: Option<MinFilter>,
    pub wrap_s: WrappingMode,
    pub wrap_t: WrappingMode,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GltfTextureBinding {
    pub texture: TextureHandle,
    pub tex_coord: u32,
    pub transform: Option<GltfTextureTransform>,
    pub sampler: GltfSampler,
}

impl GltfTextureBinding {
    pub fn effective_tex_coord(self) -> u32 {
        self.transform
            .and_then(|t| t.tex_coord)
            .unwrap_or(self.tex_coord)
    }
}

/// Typed subset of glTF material data. Unknown optional material extensions are
/// listed by name in `extensions.unrecognized`; their payloads are not retained.
#[derive(Clone, Debug)]
pub struct GltfMaterial {
    pub name: Option<String>,
    pub base_color_factor: [f32; 4],
    pub base_color: Option<GltfTextureBinding>,
    pub metallic_factor: f32,
    pub roughness_factor: f32,
    pub metallic_roughness: Option<GltfTextureBinding>,
    pub normal: Option<GltfTextureBinding>,
    pub normal_scale: f32,
    pub occlusion: Option<GltfTextureBinding>,
    pub occlusion_strength: f32,
    pub emissive: Option<GltfTextureBinding>,
    pub emissive_factor: [f32; 3],
    pub alpha_mode: GltfAlphaMode,
    pub double_sided: bool,
    pub extensions: GltfMaterialExtensions,
}

pub(super) fn load(
    document: &Document,
    material: &Material<'_>,
    textures: &mut Textures<'_>,
) -> Result<GltfMaterial, GltfError> {
    let pbr = material.pbr_metallic_roughness();
    let normal = material.normal_texture();
    let occlusion = material.occlusion_texture();
    Ok(GltfMaterial {
        name: material.name().map(str::to_owned),
        base_color_factor: pbr.base_color_factor(),
        base_color: bind_info(pbr.base_color_texture(), textures, true)?,
        metallic_factor: pbr.metallic_factor(),
        roughness_factor: pbr.roughness_factor(),
        metallic_roughness: bind_info(pbr.metallic_roughness_texture(), textures, false)?,
        normal_scale: normal
            .as_ref()
            .map_or(1.0, gltf::material::NormalTexture::scale),
        normal: normal
            .map(|v| {
                bind(
                    &v.texture(),
                    v.tex_coord(),
                    raw_transform(v.extension_value("KHR_texture_transform"))?,
                    textures,
                    false,
                )
            })
            .transpose()?,
        occlusion_strength: occlusion
            .as_ref()
            .map_or(1.0, gltf::material::OcclusionTexture::strength),
        occlusion: occlusion
            .map(|v| {
                bind(
                    &v.texture(),
                    v.tex_coord(),
                    raw_transform(v.extension_value("KHR_texture_transform"))?,
                    textures,
                    false,
                )
            })
            .transpose()?,
        emissive: bind_info(material.emissive_texture(), textures, true)?,
        emissive_factor: material.emissive_factor(),
        alpha_mode: match material.alpha_mode() {
            AlphaMode::Opaque => GltfAlphaMode::Opaque,
            AlphaMode::Mask => GltfAlphaMode::Mask {
                cutoff: material.alpha_cutoff().unwrap_or(0.5),
            },
            AlphaMode::Blend => GltfAlphaMode::Blend,
        },
        double_sided: material.double_sided(),
        extensions: extensions::load(document, material, textures)?,
    })
}

impl GltfMaterial {
    /// Whether a positive mask cutoff rounds to zero micro-units, which
    /// stock resolves as keeping every fragment.
    pub(super) fn cutoff_rounds_to_zero(&self) -> bool {
        matches!(self.alpha_mode, GltfAlphaMode::Mask { cutoff }
            if cutoff > 0.0 && (cutoff * 1_000_000.0).round() == 0.0)
    }

    pub(super) fn effective_emissive(&self) -> [f32; 3] {
        let strength = self.extensions.emissive_strength.unwrap_or(1.0);
        self.emissive_factor.map(|channel| channel * strength)
    }

    pub(super) fn active_emissive(&self) -> Option<GltfTextureBinding> {
        self.emissive
            .filter(|_| self.effective_emissive().iter().any(|&c| c > 0.0))
    }

    pub(super) fn tangent_binding(&self) -> Option<GltfTextureBinding> {
        self.normal
            .or_else(|| self.extensions.clearcoat.as_ref()?.normal_texture)
    }

    pub(super) fn active_occlusion(&self) -> Option<GltfTextureBinding> {
        self.occlusion.filter(|_| self.occlusion_strength > 0.0)
    }

    fn core_bindings(
        &self,
        occlusion: Option<GltfTextureBinding>,
        emissive: Option<GltfTextureBinding>,
    ) -> impl Iterator<Item = (&'static str, GltfTextureBinding)> {
        [
            ("baseColorTexture", self.base_color),
            ("metallicRoughnessTexture", self.metallic_roughness),
            ("normalTexture", self.normal),
            ("occlusionTexture", occlusion),
            ("emissiveTexture", emissive),
        ]
        .into_iter()
        .filter_map(|(slot, binding)| Some((slot, binding?)))
    }

    pub(super) fn stock_bindings(
        &self,
    ) -> impl Iterator<Item = (&'static str, GltfTextureBinding)> {
        self.core_bindings(self.active_occlusion(), self.active_emissive())
    }

    pub(super) fn bindings(&self) -> impl Iterator<Item = (&'static str, GltfTextureBinding)> {
        self.core_bindings(self.occlusion, self.emissive)
            .chain(self.extensions.bindings())
    }
}

pub(super) fn raw_transform(
    value: Option<&Value>,
) -> Result<Option<GltfTextureTransform>, GltfError> {
    value
        .map(|v| {
            serde_json::from_value(v.clone())
                .map_err(|e| GltfError::Invalid(format!("KHR_texture_transform: {e}")))
        })
        .transpose()
}

pub(super) fn bind_info(
    info: Option<Info<'_>>,
    textures: &mut Textures<'_>,
    srgb: bool,
) -> Result<Option<GltfTextureBinding>, GltfError> {
    info.map(|v| {
        let transform = v.texture_transform().map(|t| GltfTextureTransform {
            offset: t.offset(),
            rotation: t.rotation(),
            scale: t.scale(),
            tex_coord: t.tex_coord(),
        });
        bind(&v.texture(), v.tex_coord(), transform, textures, srgb)
    })
    .transpose()
}

pub(super) fn bind(
    texture: &Texture<'_>,
    tex_coord: u32,
    transform: Option<GltfTextureTransform>,
    textures: &mut Textures<'_>,
    srgb: bool,
) -> Result<GltfTextureBinding, GltfError> {
    let sampler = texture.sampler();
    Ok(GltfTextureBinding {
        texture: textures.texture(texture.index(), srgb)?,
        tex_coord,
        transform,
        sampler: GltfSampler {
            mag_filter: sampler.mag_filter(),
            min_filter: sampler.min_filter(),
            wrap_s: sampler.wrap_s(),
            wrap_t: sampler.wrap_t(),
        },
    })
}
