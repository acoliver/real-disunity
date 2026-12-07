use glam::{DMat2, DVec2, Vec2};
use gltf::{
    Document, Material,
    material::AlphaMode,
    texture::{Info, Texture},
};
use serde::Deserialize;
use serde_json::Value;

use crate::TextureHandle;

use super::{
    GltfError,
    extensions::{self, GltfMaterialExtensions},
    images::Textures,
    material_factors::{AuthoredFactor, StockPrecision},
};

/// Sampler enumeration re-exported for the public `GltfSampler` fields, so a
/// program that reads a binding can name its types without depending on the
/// loader's own `gltf` version.
pub use gltf::texture::{MagFilter, MinFilter, WrappingMode};

/// Compares the exact products without rounding either side of the cutoff.
pub(super) fn keeps_texel(alpha_byte: u8, factor: f64, cutoff: f64) -> bool {
    let (lhs, lhs_exp) = scaled_significand(factor, alpha_byte);
    let (rhs, rhs_exp) = scaled_significand(cutoff, 255);
    if lhs == 0 || rhs == 0 {
        return lhs >= rhs;
    }
    let lhs_top = lhs.ilog2().cast_signed() + lhs_exp;
    let rhs_top = rhs.ilog2().cast_signed() + rhs_exp;
    if lhs_top != rhs_top {
        return lhs_top > rhs_top;
    }
    // Equal top bits bound the alignment shift by the significand width.
    let low_exp = lhs_exp.min(rhs_exp);
    lhs << (lhs_exp - low_exp) >= rhs << (rhs_exp - low_exp)
}

fn scaled_significand(value: f64, scale: u8) -> (u128, i32) {
    let bits = value.to_bits();
    let biased = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1 << 52) - 1);
    let significand = if biased == 0 {
        fraction
    } else {
        (1 << 52) | fraction
    };
    (
        u128::from(significand) * u128::from(scale),
        biased.max(1) - 1023 - 52,
    )
}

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
        self.transform_uv_f64(uv.as_dvec2()).as_vec2()
    }

    pub(super) fn transform_uv_f64(self, uv: DVec2) -> DVec2 {
        DVec2::from_array(self.offset.map(f64::from)) + self.linear() * uv
    }

    pub(super) fn is_singular(self) -> bool {
        self.scale.contains(&0.0)
    }

    pub(super) fn linear(self) -> DMat2 {
        DMat2::from_angle(f64::from(self.rotation))
            * DMat2::from_diagonal(DVec2::from_array(self.scale.map(f64::from)))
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
    pub(super) precision: StockPrecision<AuthoredFactor>,
}

pub(super) fn load(
    document: &Document,
    material: &Material<'_>,
    precision: Option<&StockPrecision<Option<f64>>>,
    textures: &mut Textures<'_>,
) -> Result<GltfMaterial, GltfError> {
    let pbr = material.pbr_metallic_roughness();
    let normal = material.normal_texture();
    let occlusion = material.occlusion_texture();
    // A primitive without `material` reads the crate's default, which has no
    // JSON record, so its factors take the glTF defaults.
    let defaults = StockPrecision::default();
    let precision = precision.unwrap_or(&defaults);
    let base_color_factor = pbr.base_color_factor();
    let normal_scale = normal
        .as_ref()
        .map_or(1.0, gltf::material::NormalTexture::scale);
    let mask_cutoff = material.alpha_cutoff().unwrap_or(0.5);
    let metallic_factor = pbr.metallic_factor();
    let roughness_factor = pbr.roughness_factor();
    let emissive_factor = material.emissive_factor();
    let occlusion_strength = occlusion
        .as_ref()
        .map_or(1.0, gltf::material::OcclusionTexture::strength);
    let extensions = extensions::load(document, material, textures)?;
    let pair = AuthoredFactor::new;
    let precision = StockPrecision {
        base_color: std::array::from_fn(|i| pair(precision.base_color[i], base_color_factor[i])),
        metallic: pair(precision.metallic, metallic_factor),
        roughness: pair(precision.roughness, roughness_factor),
        mask_cutoff: pair(precision.mask_cutoff, mask_cutoff),
        normal_scale: pair(precision.normal_scale, normal_scale),
        occlusion: pair(precision.occlusion, occlusion_strength),
        emissive: std::array::from_fn(|i| pair(precision.emissive[i], emissive_factor[i])),
        extension: precision.extension.publish(&extensions),
    };
    Ok(GltfMaterial {
        name: material.name().map(str::to_owned),
        base_color_factor,
        base_color: bind_info(pbr.base_color_texture(), textures, true)?,
        metallic_factor,
        roughness_factor,
        metallic_roughness: bind_info(pbr.metallic_roughness_texture(), textures, false)?,
        normal_scale,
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
        occlusion_strength,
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
        emissive_factor,
        alpha_mode: match material.alpha_mode() {
            AlphaMode::Opaque => GltfAlphaMode::Opaque,
            AlphaMode::Mask => GltfAlphaMode::Mask {
                cutoff: mask_cutoff,
            },
            AlphaMode::Blend => GltfAlphaMode::Blend,
        },
        double_sided: material.double_sided(),
        extensions,
        precision,
    })
}

/// Rounds an authored factor to millionths, the precision the stock material
/// stores, from the exact f64 the JSON parser produced. Compare the rounded
/// values, not the bits, so a difference the stock cannot represent is not
/// reported as a loss.
pub(super) fn millionths(value: f64) -> f64 {
    // Validated f32 factors can exceed the range of an i64 in millionths.
    // Adding zero makes negative zero compare the same as positive zero.
    (value * 1_000_000.0).round() + 0.0
}

impl GltfMaterial {
    pub(super) fn alpha_factor(&self) -> f64 {
        self.precision.base_color[3].current(self.base_color_factor[3])
    }

    pub(super) fn mask_cutoff(&self, cutoff: f32) -> f64 {
        self.precision.mask_cutoff.current(cutoff)
    }

    pub(super) fn normal_scale(&self) -> f64 {
        self.precision.normal_scale.current(self.normal_scale)
    }

    pub(super) fn occlusion_strength(&self) -> f64 {
        self.precision.occlusion.current(self.occlusion_strength)
    }

    pub(super) fn emissive_strength(&self) -> f64 {
        self.extensions.emissive_strength.map_or(1.0, |strength| {
            self.precision.extension.emissive_strength.current(strength)
        })
    }

    pub(super) fn effective_emissive(&self) -> [f64; 3] {
        let strength = self.emissive_strength();
        std::array::from_fn(|i| {
            self.precision.emissive[i].current(self.emissive_factor[i]) * strength
        })
    }

    pub(super) fn stock_emission(&self) -> [f64; 3] {
        self.effective_emissive().map(millionths)
    }

    pub(super) fn active_emissive(&self) -> Option<GltfTextureBinding> {
        self.emissive
            .filter(|_| self.stock_emission().iter().any(|&c| c > 0.0))
    }

    /// The authored scale, judged on the exact f64 the JSON parser produced,
    /// so a nonzero scale that underflows `f32` or rounds to zero millionths
    /// still reports the rounding as a loss instead of reading as absent.
    pub(super) fn active_normal(&self) -> Option<GltfTextureBinding> {
        self.normal.filter(|_| self.normal_scale() != 0.0)
    }

    /// The binding the loader builds a tangent basis for: the active normal
    /// map, else a clearcoat normal map. `active` is the stock-effective
    /// normal binding, so a scale that rounds to zero or clamps to zero
    /// supplies no basis.
    pub(super) fn tangent_binding(
        &self,
        active: Option<GltfTextureBinding>,
    ) -> Option<GltfTextureBinding> {
        active.or_else(|| self.extensions.clearcoat.as_ref()?.normal_texture)
    }

    pub(super) fn active_occlusion(&self) -> Option<GltfTextureBinding> {
        self.occlusion
            .filter(|_| millionths(self.occlusion_strength()) > 0.0)
    }

    fn core_bindings(
        &self,
        normal: Option<GltfTextureBinding>,
        occlusion: Option<GltfTextureBinding>,
        emissive: Option<GltfTextureBinding>,
    ) -> impl Iterator<Item = (&'static str, GltfTextureBinding)> {
        [
            ("baseColorTexture", self.base_color),
            ("metallicRoughnessTexture", self.metallic_roughness),
            ("normalTexture", normal),
            ("occlusionTexture", occlusion),
            ("emissiveTexture", emissive),
        ]
        .into_iter()
        .filter_map(|(slot, binding)| Some((slot, binding?)))
    }

    /// The stock slots and bindings with `normal` decided by the caller. The
    /// lossy path clamps and rounds the scale before deciding, so it passes
    /// the effective binding here instead of the authored one.
    pub(super) fn stock_bindings_with(
        &self,
        normal: Option<GltfTextureBinding>,
    ) -> impl Iterator<Item = (&'static str, GltfTextureBinding)> {
        self.core_bindings(normal, self.active_occlusion(), self.active_emissive())
    }

    pub(super) fn bindings(&self) -> impl Iterator<Item = (&'static str, GltfTextureBinding)> {
        self.core_bindings(self.normal, self.occlusion, self.emissive)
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
