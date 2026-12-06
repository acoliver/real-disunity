use glam::{Mat2, Vec2};
use gltf::{
    Document, Material,
    material::AlphaMode,
    texture::{Info, MagFilter, MinFilter, Texture, WrappingMode},
};
use num_traits::ToPrimitive;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    SceneAlphaMode, SceneAmbientOcclusion, SceneMaterial, SceneMaterialFeatures,
    SceneMaterialParts, SceneNormalEncoding, SceneNormalY, SceneTint, TextureHandle,
};

use super::{
    GltfError,
    extensions::{self, GltfMaterialExtensions},
    images::Textures,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GltfAlphaMode {
    Opaque,
    Mask { cutoff: f32 },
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
        Vec2::from_array(self.offset)
            + Mat2::from_angle(self.rotation) * (Vec2::from_array(self.scale) * uv)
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

#[derive(Clone, Debug)]
pub struct GltfMaterial {
    pub name: Option<String>,
    /// Stock scene mapping; `None` for blend, which the stock mesh renderer cannot draw.
    pub scene_material: Option<SceneMaterial>,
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
    let mut result = GltfMaterial {
        name: material.name().map(str::to_owned),
        scene_material: None,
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
    };
    result.scene_material = result.stock_material(textures)?;
    Ok(result)
}

impl GltfMaterial {
    fn stock_material(
        &self,
        textures: &mut Textures<'_>,
    ) -> Result<Option<SceneMaterial>, GltfError> {
        let alpha_mode = match self.alpha_mode {
            GltfAlphaMode::Opaque => SceneAlphaMode::Opaque,
            GltfAlphaMode::Mask { cutoff } => SceneAlphaMode::Mask {
                cutoff_micro: unit(cutoff, "alpha cutoff")?,
            },
            GltfAlphaMode::Blend => return Ok(None),
        };
        let albedo = match self.base_color {
            Some(v) => v.texture,
            None => textures.white()?,
        };
        let [r, g, b, a] = self.base_color_factor;
        let tint = SceneTint::new([
            unit(r, "base color")?,
            unit(g, "base color")?,
            unit(b, "base color")?,
        ])?;
        let material = SceneMaterial::new(SceneMaterialParts {
            albedo,
            normal: self.normal.map(|v| v.texture),
            roughness_metallic: self.metallic_roughness.map(|v| v.texture),
            ambient_occlusion: self.occlusion.map(|v| v.texture),
            self_illumination: self.emissive.map(|v| v.texture),
            roughness_micro: unit(self.roughness_factor, "roughness")?,
            metalness_micro: unit(self.metallic_factor, "metallic")?,
            alpha_mode,
            double_sided: self.double_sided,
        })?
        .with_normal_encoding(SceneNormalEncoding::Rgb, SceneNormalY::Up)
        .with_normal_scale(scalar(self.normal_scale, 4.0, "normal scale")?)?
        .with_alpha_factor(unit(a, "alpha factor")?)?
        .with_features(SceneMaterialFeatures {
            tint,
            ambient_occlusion: SceneAmbientOcclusion::new(
                unit(self.occlusion_strength, "occlusion strength")?,
                false,
            )?,
            wind: None,
            layer: None,
            translucency: None,
        })?;
        Ok(Some(material))
    }
}

fn scalar(value: f32, max: f32, field: &str) -> Result<u32, GltfError> {
    if !(0.0..=max).contains(&value) {
        return Err(GltfError::Invalid(format!("{field} is outside 0..={max}")));
    }
    Ok((value * 1_000_000.0)
        .round()
        .to_u32()
        .expect("validated material scalar fits u32"))
}

fn unit(value: f32, field: &str) -> Result<u32, GltfError> {
    scalar(value, 1.0, field)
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
        texture: textures.image(&texture.source(), srgb)?,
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
