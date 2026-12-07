use glam::DVec2;
use num_traits::ToPrimitive;

use crate::{
    SceneAlphaMode, SceneAmbientOcclusion, SceneMaterial, SceneMaterialFeatures,
    SceneMaterialParts, SceneMesh, SceneMeshLod, SceneNormalEncoding, SceneNormalY, SceneTint,
    SceneVertex, TextureHandle,
};

use super::{
    GltfAlphaMode, GltfAsset, GltfAssetParts, GltfError, GltfMaterial, GltfPrimitive,
    GltfTextureBinding, GltfTextureTransform, StockLoss,
    geometry::quantize,
    material_factors,
    materials::{keeps_texel, millionths},
    select_uv,
    stock_frames::{FramePlan, Regenerated},
    stock_losses::{core_losses, extension_losses},
};

#[derive(Debug)]
pub struct StockConversionError {
    pub material: Option<String>,
    pub material_index: Option<usize>,
    pub slot: &'static str,
    pub reason: String,
    source: Option<Box<GltfError>>,
}

impl std::fmt::Display for StockConversionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "stock conversion of material {:?} (index {:?}), {}: {}",
            self.material, self.material_index, self.slot, self.reason
        )
    }
}

impl std::error::Error for StockConversionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &dyn std::error::Error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Mapping {
    pub(super) set: u32,
    pub(super) transform: GltfTextureTransform,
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
    frames: FramePlan,
}

impl Prepared {
    fn mask_loss(&self, raw: &GltfMaterial) -> Option<StockLoss> {
        let (GltfAlphaMode::Mask { cutoff }, SceneAlphaMode::Mask { cutoff_micro }) =
            (raw.alpha_mode, self.material.alpha_mode())
        else {
            return None;
        };
        let factor = raw.alpha_factor();
        let cutoff = raw.mask_cutoff(cutoff);
        let stock_factor = i64::from(self.material.alpha_factor_micro());
        let stock_cutoff = i64::from(cutoff_micro);
        let first = if raw.base_color.is_some() { 0 } else { 255 };
        (first..=255)
            .any(|k| {
                let stock = i64::from(k) * stock_factor >= 255 * stock_cutoff;
                keeps_texel(k, factor, cutoff) != stock
            })
            .then_some(StockLoss::MaskCoverage)
    }

    fn normal_scale_loss(&self, raw: &GltfMaterial) -> Option<StockLoss> {
        (raw.active_normal().is_some()
            && (0.0..=MAX_NORMAL_SCALE).contains(&raw.normal_scale())
            && self.material.normal_scale_micro() == 0)
            .then_some(StockLoss::NormalScaleRoundsToZero)
    }

    fn frame_loss(
        &self,
        primitive: &GltfPrimitive,
        normal: Option<GltfTextureBinding>,
    ) -> Option<StockLoss> {
        if !matches!(self.frames, FramePlan::Regenerate) || normal.is_none() {
            return None;
        }
        if primitive.authored_tangents {
            Some(StockLoss::RegeneratedTangents)
        } else if !primitive.tangents_generated() {
            Some(StockLoss::GeneratedTangents)
        } else {
            None
        }
    }
}

const MAX_NORMAL_SCALE: f64 = 4.0;

#[derive(Clone, Copy)]
struct FactorAdjustments {
    normal_scale: Option<f64>,
    fully_masked: bool,
}

impl FactorAdjustments {
    const NONE: Self = Self {
        normal_scale: None,
        fully_masked: false,
    };

    fn for_lossy(raw: &GltfMaterial) -> Self {
        let scale = raw.normal_scale();
        Self {
            normal_scale: (scale.is_finite() && !(0.0..=MAX_NORMAL_SCALE).contains(&scale))
                .then(|| scale.clamp(0.0, MAX_NORMAL_SCALE)),
            fully_masked: matches!(raw.alpha_mode, GltfAlphaMode::Mask { cutoff } if raw.mask_cutoff(cutoff).is_finite() && raw.mask_cutoff(cutoff) > 1.0),
        }
    }

    /// The normal binding the stock material actually uses: the raw binding
    /// when the scale survives clamping and rounding, otherwise none. The
    /// lossy path decides this once, after clamping, and uses it for the UV
    /// compatibility check, the tangent plan and the back-face loss.
    fn effective_normal(self, raw: &GltfMaterial) -> Option<GltfTextureBinding> {
        let binding = raw.active_normal()?;
        match self.normal_scale {
            // Clamped to zero: the stock drops the map.
            Some(0.0) => None,
            // Clamped to a positive value: the stock keeps the map.
            Some(_) => Some(binding),
            // Unclamped: the stock keeps the binding when the scale rounds
            // to a nonzero millionth. A scale that rounds to zero drops it.
            None => (millionths(raw.normal_scale()) != 0.0).then_some(binding),
        }
    }

    fn losses(self) -> impl Iterator<Item = StockLoss> {
        [
            self.normal_scale.map(|_| StockLoss::ClampedNormalScale),
            self.fully_masked.then_some(StockLoss::FullyMasked),
        ]
        .into_iter()
        .flatten()
    }
}

struct Conversion<'a> {
    index: Option<usize>,
    raw: &'a GltfMaterial,
}

type StockResult = (SceneMesh, SceneMaterial);

// Share the error contract across strict entry points without duplicating the list.
macro_rules! strict_stock_errors {
    () => {
        r"

Strict conversion assumes the renderer’s default ambient-only occlusion policy.
Numeric factors are stored in millionths. Beyond mask coverage and zero-rounding checks, differences below that precision are not reported.
Omitted sampler filters select stock defaults. The mask coverage comparison covers texel alpha values and excludes filtered samples.

# Errors

Returns `StockConversionError` for these conditions, where applicable:

- The requested mesh or primitive index does not exist (indexed conversion only).
- The primitive’s material is absent from the asset tables (asset-based entry points only).
- The alpha mode is blend.
- There is no base-colour texture and no white albedo handle was supplied.
- A base-colour factor component (including alpha) is non-finite or outside `0..=1`.
- The roughness factor is non-finite or outside `0..=1`.
- The metallic factor is non-finite or outside `0..=1`.
- The mask cutoff is non-finite or outside `0..=1`.
- The normal scale is non-finite or outside `0..=4`.
- The occlusion strength is non-finite or outside `0..=1`.
- Stock rounding changes mask coverage for any possible RGBA8 base-colour texel alpha (only opaque alpha when untextured).
- A nonzero scale on a bound normal texture rounds to zero.
- Active stock texture slots use different UV sets or transforms.
- The selected UV stream is missing.
- The selected UV stream count differs from the mesh vertex count.
- A transformed UV is non-finite or cannot be stored in stock micro-units.
- A mirrored tangent cannot be stored in stock micro-units.
- The primitive has non-white vertex colours.
- An active texture binding uses a sampler other than repeat, trilinear minification and linear magnification (including omitted filter defaults).
- A bound occlusion texture has strength strictly between zero and one.
- Effective emission is nonzero without an emissive texture.
- Effective emission is non-grey.
- An emissive texture is active.
- A double-sided material has an active normal texture.
- A normal texture would use a generated tangent basis instead of tangents authored in the file. Strict does not check the authoring algorithm.
- The UV mapping of an active normal texture would require replacing authored tangents.
- `KHR_materials_clearcoat` has a positive factor.
- `KHR_materials_emissive_strength` has a non-unit multiplier with nonzero effective emission.
- `KHR_materials_ior` specifies an IOR other than 1.5.
- `KHR_materials_sheen` has a positive colour component.
- `KHR_materials_specular` has a non-unit factor or colour component, or specifies a texture.
- `KHR_materials_transmission` has a positive factor.
- The material declares an unrecognized extension, including an optional one.
"
    };
}

impl GltfAsset {
    /// Checks stock compatibility without consuming or cloning the mesh.
    /// Pass a primitive from this asset.
    #[doc = strict_stock_errors!()]
    pub fn validate_stock(&self, primitive: &GltfPrimitive) -> Result<(), StockConversionError> {
        let conversion = resolve_material(primitive.material, self.material(primitive.material))?;
        let prep = conversion.prepare_strict(primitive, self.white_texture)?;
        if let Some((slot, mapping)) = prep.mapping {
            let uv = mapping_uv(primitive, mapping, slot, &conversion)?;
            if matches!(prep.frames, FramePlan::Regenerate) {
                conversion.regenerate(primitive, uv, slot, mapping)?;
            }
            for (vertex, &uv) in primitive
                .mesh
                .lods()
                .iter()
                .flat_map(SceneMeshLod::vertices)
                .zip(uv)
            {
                conversion.bake_vertex(vertex, uv, slot, mapping, prep.frames)?;
            }
        }
        Ok(())
    }

    /// Converts one primitive and its material from this asset, cloning only the scene mesh.
    /// Texture handles in the returned material still refer to this asset's texture table.
    #[doc = strict_stock_errors!()]
    pub fn stock_primitive(
        &self,
        mesh_index: usize,
        primitive_index: usize,
    ) -> Result<(SceneMesh, SceneMaterial), StockConversionError> {
        let primitive = self
            .meshes
            .get(mesh_index)
            .and_then(|mesh| mesh.primitives.get(primitive_index))
            .ok_or_else(|| missing_primitive(mesh_index, primitive_index))?;
        let conversion = resolve_material(primitive.material, self.material(primitive.material))?;
        let prep = conversion.prepare_strict(primitive, self.white_texture)?;
        let regenerated = conversion.regeneration(primitive, &prep)?;
        let uv = prep
            .mapping
            .and_then(|(_, mapping)| primitive.uv_set(mapping.set));
        conversion.bake(&prep, primitive.mesh.clone(), uv, regenerated)
    }
}

fn missing_primitive(mesh: usize, primitive: usize) -> StockConversionError {
    StockConversionError {
        material: None,
        material_index: None,
        slot: "primitive",
        reason: format!("mesh {mesh} has no primitive {primitive}"),
        source: None,
    }
}

fn resolve_material(
    index: Option<usize>,
    raw: Option<&GltfMaterial>,
) -> Result<Conversion<'_>, StockConversionError> {
    let raw = raw.ok_or_else(|| StockConversionError {
        material: None,
        material_index: index,
        slot: "material",
        reason: "primitive material is not in this asset".to_owned(),
        source: None,
    })?;
    Ok(Conversion { index, raw })
}

impl GltfAssetParts {
    /// Removes one primitive and converts it with its own material and this asset's white texture.
    /// On success, subsequent primitive indices in the same mesh shift down by one.
    #[doc = strict_stock_errors!()]
    pub fn take_stock_primitive(
        &mut self,
        mesh: usize,
        primitive: usize,
    ) -> Result<(SceneMesh, SceneMaterial), StockConversionError> {
        let primitives = &mut self
            .meshes
            .get_mut(mesh)
            .ok_or_else(|| missing_primitive(mesh, primitive))?
            .primitives;
        let source = primitives
            .get(primitive)
            .ok_or_else(|| missing_primitive(mesh, primitive))?;
        let index = source.material;
        let raw = match index {
            Some(index) => self.materials.get(index),
            None => self.default_material.as_ref(),
        };
        let conversion = resolve_material(index, raw)?;
        let prep = conversion.prepare_strict(source, self.white_texture)?;
        let regenerated = conversion.regeneration(source, &prep)?;
        if let Some((slot, mapping)) = prep.mapping {
            for (vertex, &uv) in source
                .mesh
                .lods()
                .iter()
                .flat_map(SceneMeshLod::vertices)
                .zip(mapping_uv(source, mapping, slot, &conversion)?)
            {
                conversion.bake_vertex(vertex, uv, slot, mapping, prep.frames)?;
            }
        }
        primitives
            .remove(primitive)
            .bake(&conversion, &prep, regenerated)
    }
}

fn mapping_uv<'a>(
    primitive: &'a GltfPrimitive,
    mapping: Mapping,
    slot: &'static str,
    conversion: &Conversion<'_>,
) -> Result<&'a [[f32; 2]], StockConversionError> {
    primitive
        .uv_set(mapping.set)
        .ok_or_else(|| conversion.error(slot, &format!("missing TEXCOORD_{}", mapping.set)))
}

impl GltfPrimitive {
    /// Consumes the primitive with a caller-supplied material override and bakes the shared UV mapping.
    /// Use `GltfAssetParts::take_stock_primitive` to resolve the primitive's own material.
    #[doc = strict_stock_errors!()]
    pub fn into_stock(
        self,
        material: &GltfMaterial,
        white_texture: Option<TextureHandle>,
    ) -> Result<(SceneMesh, SceneMaterial), StockConversionError> {
        let conversion = Conversion {
            index: self.material,
            raw: material,
        };
        let prep = conversion.prepare_strict(&self, white_texture)?;
        let regenerated = conversion.regeneration(&self, &prep)?;
        self.bake(&conversion, &prep, regenerated)
    }

    /// Converts with visible losses. The last result contains the slots that were omitted or approximated.
    /// Use `into_stock_with_losses` to distinguish kinds of loss in the same slot.
    pub fn into_stock_lossy(
        self,
        material: &GltfMaterial,
        white_texture: Option<TextureHandle>,
    ) -> Result<(SceneMesh, SceneMaterial, Vec<&'static str>), StockConversionError> {
        let (mesh, material, losses) = self.into_stock_with_losses(material, white_texture)?;
        Ok((
            mesh,
            material,
            losses.into_iter().map(StockLoss::slot).collect(),
        ))
    }

    /// Converts with a caller-supplied material and reports each omitted or approximated feature and its glTF slot.
    /// Blend, incompatible UV mappings and invalid geometry remain errors.
    /// If tangent regeneration or application fails, the conversion error carries the typed loader error.
    pub fn into_stock_with_losses(
        self,
        material: &GltfMaterial,
        white_texture: Option<TextureHandle>,
    ) -> Result<(SceneMesh, SceneMaterial, Vec<StockLoss>), StockConversionError> {
        let conversion = Conversion {
            index: self.material,
            raw: material,
        };
        conversion.validate_factors()?;
        let adjustments = FactorAdjustments::for_lossy(material);
        let prep = conversion.prepare(&self, white_texture, adjustments)?;
        let normal = adjustments.effective_normal(material);
        let losses = extension_losses(material)
            .chain(prep.mask_loss(material))
            .chain(prep.normal_scale_loss(material))
            .chain(core_losses(material, &self, normal))
            .chain(adjustments.losses())
            .chain(prep.frame_loss(&self, normal))
            .collect();
        let regenerated = conversion.regeneration(&self, &prep)?;
        let (mesh, material) = self.bake(&conversion, &prep, regenerated)?;
        Ok((mesh, material, losses))
    }

    fn bake(
        self,
        conversion: &Conversion<'_>,
        prep: &Prepared,
        regenerated: Option<Regenerated>,
    ) -> Result<StockResult, StockConversionError> {
        let uv = prep.mapping.and_then(|(_, mapping)| {
            select_uv(
                mapping.set,
                self.uv0.as_ref(),
                self.uv1.as_ref(),
                &self.extra_uvs,
            )
        });
        conversion.bake(prep, self.mesh, uv, regenerated)
    }
}

impl Conversion<'_> {
    fn error(&self, slot: &'static str, reason: &(impl ToString + ?Sized)) -> StockConversionError {
        StockConversionError {
            material: self.raw.name.clone(),
            material_index: self.index,
            slot,
            reason: reason.to_string(),
            source: None,
        }
    }

    fn frame_error(&self, slot: &'static str, source: GltfError) -> StockConversionError {
        StockConversionError {
            material: self.raw.name.clone(),
            material_index: self.index,
            slot,
            reason: source.to_string(),
            source: Some(Box::new(source)),
        }
    }

    fn prepare_strict(
        &self,
        primitive: &GltfPrimitive,
        white_texture: Option<TextureHandle>,
    ) -> Result<Prepared, StockConversionError> {
        self.validate_factors()?;
        if let Some(loss) = extension_losses(self.raw).next() {
            return Err(self.loss_error(loss));
        }
        let prep = self.prepare(primitive, white_texture, FactorAdjustments::NONE)?;
        let normal = self.raw.active_normal();
        if let Some(loss) = prep
            .mask_loss(self.raw)
            .or_else(|| prep.normal_scale_loss(self.raw))
            .or_else(|| core_losses(self.raw, primitive, normal).next())
            .or_else(|| prep.frame_loss(primitive, normal))
        {
            return Err(self.loss_error(loss));
        }
        Ok(prep)
    }

    fn validate_factors(&self) -> Result<(), StockConversionError> {
        material_factors::validate_stock(self.raw)
            .map_err(|field| self.error(field, material_factors::RANGE_ERROR))
    }

    fn loss_error(&self, loss: StockLoss) -> StockConversionError {
        if let StockLoss::UnrecognizedExtension { index } = loss {
            let name = &self.raw.extensions.unrecognized[index];
            return self.error(loss.slot(), &format!("{name}: {}", loss.reason()));
        }
        self.error(loss.slot(), loss.reason())
    }

    fn regeneration(
        &self,
        primitive: &GltfPrimitive,
        prep: &Prepared,
    ) -> Result<Option<Regenerated>, StockConversionError> {
        match (prep.frames, prep.mapping) {
            (FramePlan::Regenerate, Some((slot, mapping))) => {
                let uv = mapping_uv(primitive, mapping, slot, self)?;
                self.regenerate(primitive, uv, slot, mapping).map(Some)
            }
            _ => Ok(None),
        }
    }

    fn regenerate(
        &self,
        primitive: &GltfPrimitive,
        uv: &[[f32; 2]],
        slot: &'static str,
        mapping: Mapping,
    ) -> Result<Regenerated, StockConversionError> {
        Regenerated::new(primitive, uv, mapping).map_err(|e| self.frame_error(slot, e))
    }

    fn bake(
        &self,
        prep: &Prepared,
        mut mesh: SceneMesh,
        uv: Option<&[[f32; 2]]>,
        regenerated: Option<Regenerated>,
    ) -> Result<StockResult, StockConversionError> {
        if let Some((slot, mapping)) = prep.mapping {
            let uv = uv.expect("prepared stock mapping has a UV stream");
            for (vertex, &uv) in mesh.vertices_mut().zip(uv) {
                let (coord, tangent) = self.bake_vertex(vertex, uv, slot, mapping, prep.frames)?;
                vertex.texcoord_micro = coord;
                vertex.tangent_micro = tangent;
            }
            if let Some(regenerated) = regenerated {
                mesh = regenerated
                    .apply(&mesh)
                    .map_err(|e| self.frame_error(slot, e))?;
            }
        }
        Ok((mesh, prep.material))
    }

    fn bake_vertex(
        &self,
        vertex: &SceneVertex,
        uv: [f32; 2],
        slot: &'static str,
        mapping: Mapping,
        frames: FramePlan,
    ) -> Result<([i64; 2], Option<[i64; 4]>), StockConversionError> {
        let coord = self.uv(mapping, uv, slot)?;
        let frame = match frames {
            FramePlan::Transform(tangent) if vertex.tangent_micro.is_some() => {
                Some(tangent.apply(vertex).ok_or_else(|| {
                    self.error(slot, "mirrored tangent is outside scene precision range")
                })?)
            }
            _ => vertex.tangent_micro,
        };
        Ok((coord, frame))
    }

    fn prepare(
        &self,
        primitive: &GltfPrimitive,
        white_texture: Option<TextureHandle>,
        adjustments: FactorAdjustments,
    ) -> Result<Prepared, StockConversionError> {
        let emissive = self.raw.active_emissive();
        let normal = adjustments.effective_normal(self.raw);
        let material = self.material(white_texture, emissive, adjustments, normal)?;
        let mut bindings = self.raw.stock_bindings_with(normal);
        let Some((slot, first)) = bindings.next() else {
            return Ok(Prepared {
                material,
                mapping: None,
                frames: FramePlan::Preserve,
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
        let frames = FramePlan::new(primitive, normal.is_some(), mapping);
        Ok(Prepared {
            material,
            mapping: Some((slot, mapping)),
            frames,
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
                .transform_uv_f64(DVec2::from_array(uv.map(f64::from)))
                .to_array(),
            1_000_000.0,
        )
        .map_err(|e| self.error(slot, &e))
    }

    fn material(
        &self,
        white_texture: Option<TextureHandle>,
        emissive: Option<GltfTextureBinding>,
        adjustments: FactorAdjustments,
        normal: Option<GltfTextureBinding>,
    ) -> Result<SceneMaterial, StockConversionError> {
        let raw = self.raw;
        let alpha_mode = match raw.alpha_mode {
            GltfAlphaMode::Opaque => SceneAlphaMode::Opaque,
            // Stock keeps fragments with alpha equal to the cutoff, so clamping alone
            // would leave fully opaque fragments visible.
            GltfAlphaMode::Mask { .. } if adjustments.fully_masked => SceneAlphaMode::Mask {
                cutoff_micro: 1_000_000,
            },
            GltfAlphaMode::Mask { cutoff } => SceneAlphaMode::Mask {
                cutoff_micro: self.scalar(raw.mask_cutoff(cutoff), 1.0, "alphaCutoff")?,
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
        let alpha = self.scalar(raw.alpha_factor(), 1.0, "baseColorFactor")?;
        let normal_scale = adjustments
            .normal_scale
            .unwrap_or_else(|| raw.normal_scale());
        let tint = SceneTint::new([
            self.tint_channel(0)?,
            self.tint_channel(1)?,
            self.tint_channel(2)?,
        ])
        .map_err(|e| self.error("baseColorFactor", &e))?;
        let mat = SceneMaterial::new(SceneMaterialParts {
            albedo,
            normal: normal.map(|v| v.texture),
            roughness_metallic: raw.metallic_roughness.map(|v| v.texture),
            ambient_occlusion: raw.active_occlusion().map(|v| v.texture),
            self_illumination: emissive.map(|v| v.texture),
            roughness_micro: self.scalar(
                raw.precision.roughness.current(raw.roughness_factor),
                1.0,
                "roughnessFactor",
            )?,
            metalness_micro: self.scalar(
                raw.precision.metallic.current(raw.metallic_factor),
                1.0,
                "metallicFactor",
            )?,
            alpha_mode,
            double_sided: raw.double_sided,
        })
        .map_err(|e| self.error("material", &e))?
        .with_normal_encoding(SceneNormalEncoding::Rgb, SceneNormalY::Up)
        .with_normal_scale(self.scalar(normal_scale, MAX_NORMAL_SCALE, "normalTexture.scale")?)
        .map_err(|e| self.error("normalTexture.scale", &e))?
        .with_alpha_factor(if adjustments.fully_masked { 0 } else { alpha })
        .map_err(|e| self.error("baseColorFactor", &e))?;
        mat.with_features(SceneMaterialFeatures {
            tint,
            ambient_occlusion: SceneAmbientOcclusion::UNOCCLUDED,
            wind: None,
            layer: None,
            translucency: None,
        })
        .map_err(|e| self.error("material", &e))
    }

    fn tint_channel(&self, i: usize) -> Result<u32, StockConversionError> {
        let raw = self.raw;
        self.scalar(
            raw.precision.base_color[i].current(raw.base_color_factor[i]),
            1.0,
            "baseColorFactor",
        )
    }

    fn scalar(
        &self,
        value: f64,
        max: f64,
        slot: &'static str,
    ) -> Result<u32, StockConversionError> {
        if !(0.0..=max).contains(&value) {
            return Err(self.error(
                slot,
                &format!("value {value} is outside stock range 0..={max}"),
            ));
        }
        // Multiply in f64 before rounding: an f32 product can land exactly on
        // 0.5 and round up, which would hide a scale that should round to zero.
        Ok(millionths(value)
            .to_u32()
            .expect("validated material scalar fits u32"))
    }
}
