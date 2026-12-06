use glam::Vec2;
use num_traits::ToPrimitive;
use thiserror::Error;

use crate::{
    SceneAlphaMode, SceneAmbientOcclusion, SceneMaterial, SceneMaterialFeatures,
    SceneMaterialParts, SceneMesh, SceneNormalEncoding, SceneNormalY, SceneTint, TextureHandle,
};

use super::{
    GltfAlphaMode, GltfAsset, GltfMaterial, GltfPrimitive, GltfTextureBinding,
    GltfTextureTransform, geometry::quantize, select_uv,
};

#[derive(Debug, Error)]
#[error("stock conversion of material {material:?} (index {material_index:?}), {slot}: {reason}")]
pub struct StockConversionError {
    pub material: Option<String>,
    pub material_index: Option<usize>,
    pub slot: &'static str,
    pub reason: String,
}

#[derive(Clone, Copy, PartialEq)]
struct Mapping {
    set: u32,
    transform: GltfTextureTransform,
}

impl From<GltfTextureBinding> for Mapping {
    fn from(binding: GltfTextureBinding) -> Self {
        Self {
            set: binding.effective_tex_coord(),
            transform: GltfTextureTransform {
                tex_coord: None,
                ..binding.transform.unwrap_or_default()
            },
        }
    }
}

struct Prepared {
    material: SceneMaterial,
    mapping: Option<(&'static str, Mapping)>,
}

struct Conversion<'a> {
    index: Option<usize>,
    raw: &'a GltfMaterial,
}

impl GltfAsset {
    /// Checks stock compatibility without consuming or cloning the mesh.
    /// Pass a primitive from this asset.
    pub fn validate_stock(&self, primitive: &GltfPrimitive) -> Result<(), StockConversionError> {
        let raw = self
            .material(primitive.material)
            .ok_or_else(|| StockConversionError {
                material: None,
                material_index: primitive.material,
                slot: "material",
                reason: "primitive material is not in this asset".to_owned(),
            })?;
        let conversion = Conversion {
            index: primitive.material,
            raw,
        };
        let mapping = conversion.prepare(primitive, self.white_texture)?.mapping;
        if let Some((slot, mapping)) = mapping {
            let uv = primitive
                .uv_set(mapping.set)
                .expect("stock mapping validated");
            for &uv in uv {
                conversion.uv(mapping, uv, slot)?;
            }
        }
        Ok(())
    }
}

impl GltfPrimitive {
    /// Consumes the primitive and bakes the shared stock texture mapping into its mesh.
    /// Pass the material for `self.material` and the white handle from the same asset parts.
    pub fn into_stock(
        self,
        material: &GltfMaterial,
        white_texture: Option<TextureHandle>,
    ) -> Result<(SceneMesh, SceneMaterial), StockConversionError> {
        let conversion = Conversion {
            index: self.material,
            raw: material,
        };
        let Prepared { material, mapping } = conversion.prepare(&self, white_texture)?;
        let mut mesh = self.mesh;
        if let Some((slot, mapping)) = mapping {
            let uv = select_uv(
                mapping.set,
                self.uv0.as_ref(),
                self.uv1.as_ref(),
                &self.extra_uvs,
            )
            .expect("stock mapping validated");
            for (dst, &src) in mesh.texcoords_mut().zip(uv) {
                *dst = conversion.uv(mapping, src, slot)?;
            }
        }
        Ok((mesh, material))
    }
}

impl Conversion<'_> {
    fn error(&self, slot: &'static str, reason: &(impl ToString + ?Sized)) -> StockConversionError {
        StockConversionError {
            material: self.raw.name.clone(),
            material_index: self.index,
            slot,
            reason: reason.to_string(),
        }
    }

    fn prepare(
        &self,
        primitive: &GltfPrimitive,
        white_texture: Option<TextureHandle>,
    ) -> Result<Prepared, StockConversionError> {
        let emissive = self.active_emissive();
        let material = self.material(white_texture, emissive)?;
        let mut bindings = self.raw.core_bindings(emissive);
        let Some((slot, first)) = bindings.next() else {
            return Ok(Prepared {
                material,
                mapping: None,
            });
        };
        let mapping = Mapping::from(first);
        for (other_slot, binding) in bindings {
            if Mapping::from(binding) != mapping {
                return Err(self.error(
                    other_slot,
                    &format!("UV set or transform differs from {slot}"),
                ));
            }
        }
        let uv = primitive
            .uv_set(mapping.set)
            .ok_or_else(|| self.error(slot, &format!("missing TEXCOORD_{}", mapping.set)))?;
        if uv.len()
            != primitive
                .mesh
                .lods()
                .iter()
                .map(|lod| lod.vertices().len())
                .sum::<usize>()
        {
            return Err(self.error(slot, "UV count differs from vertex count"));
        }
        Ok(Prepared {
            material,
            mapping: Some((slot, mapping)),
        })
    }

    fn uv(
        &self,
        mapping: Mapping,
        uv: [f32; 2],
        slot: &'static str,
    ) -> Result<[i64; 2], StockConversionError> {
        quantize(
            mapping
                .transform
                .transform_uv(Vec2::from_array(uv))
                .to_array(),
            1_000_000.0,
        )
        .map_err(|e| self.error(slot, &e))
    }

    fn active_emissive(&self) -> Option<GltfTextureBinding> {
        let strength = self.raw.extensions.emissive_strength.unwrap_or(1.0);
        self.raw.emissive.filter(|_| {
            self.raw
                .emissive_factor
                .iter()
                .any(|channel| channel * strength > 0.0)
        })
    }

    fn material(
        &self,
        white_texture: Option<TextureHandle>,
        emissive: Option<GltfTextureBinding>,
    ) -> Result<SceneMaterial, StockConversionError> {
        let raw = self.raw;
        let alpha_mode = match raw.alpha_mode {
            GltfAlphaMode::Opaque => SceneAlphaMode::Opaque,
            GltfAlphaMode::Mask { cutoff } => SceneAlphaMode::Mask {
                cutoff_micro: self.scalar(cutoff, 1.0, "alphaCutoff")?,
            },
            GltfAlphaMode::Blend => {
                return Err(self.error("alphaMode", "blend has no stock material"));
            }
        };
        let albedo = raw
            .base_color
            .map(|v| v.texture)
            .or(white_texture)
            .ok_or_else(|| self.error("baseColorTexture", "missing white albedo handle"))?;
        let [r, g, b, a] = raw.base_color_factor;
        let tint = SceneTint::new([
            self.scalar(r, 1.0, "baseColorFactor")?,
            self.scalar(g, 1.0, "baseColorFactor")?,
            self.scalar(b, 1.0, "baseColorFactor")?,
        ])
        .map_err(|e| self.error("baseColorFactor", &e))?;
        let mat = SceneMaterial::new(SceneMaterialParts {
            albedo,
            normal: raw.normal.map(|v| v.texture),
            roughness_metallic: raw.metallic_roughness.map(|v| v.texture),
            ambient_occlusion: raw.occlusion.map(|v| v.texture),
            self_illumination: emissive.map(|v| v.texture),
            roughness_micro: self.scalar(raw.roughness_factor, 1.0, "roughnessFactor")?,
            metalness_micro: self.scalar(raw.metallic_factor, 1.0, "metallicFactor")?,
            alpha_mode,
            double_sided: raw.double_sided,
        })
        .map_err(|e| self.error("material", &e))?
        .with_normal_encoding(SceneNormalEncoding::Rgb, SceneNormalY::Up)
        .with_normal_scale(self.scalar(raw.normal_scale, 4.0, "normalTexture.scale")?)
        .map_err(|e| self.error("normalTexture.scale", &e))?
        .with_alpha_factor(self.scalar(a, 1.0, "baseColorFactor")?)
        .map_err(|e| self.error("baseColorFactor", &e))?;
        let ambient_occlusion = SceneAmbientOcclusion::new(
            self.scalar(raw.occlusion_strength, 1.0, "occlusionTexture.strength")?,
            false,
        )
        .map_err(|e| self.error("occlusionTexture.strength", &e))?;
        mat.with_features(SceneMaterialFeatures {
            tint,
            ambient_occlusion,
            wind: None,
            layer: None,
            translucency: None,
        })
        .map_err(|e| self.error("material", &e))
    }

    fn scalar(
        &self,
        value: f32,
        max: f32,
        slot: &'static str,
    ) -> Result<u32, StockConversionError> {
        if !(0.0..=max).contains(&value) {
            return Err(self.error(
                slot,
                &format!("value {value} is outside stock range 0..={max}"),
            ));
        }
        Ok((value * 1_000_000.0)
            .round()
            .to_u32()
            .expect("validated material scalar fits u32"))
    }
}
