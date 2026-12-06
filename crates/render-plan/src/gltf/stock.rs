use glam::{DVec2, DVec3, Vec2};
use num_traits::ToPrimitive;
use thiserror::Error;

use crate::{
    SceneAlphaMode, SceneAmbientOcclusion, SceneMaterial, SceneMaterialFeatures,
    SceneMaterialParts, SceneMesh, SceneMeshLod, SceneNormalEncoding, SceneNormalY, SceneTint,
    SceneVertex, TextureHandle,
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
    tangent: Option<TangentTransform>,
}

struct Conversion<'a> {
    index: Option<usize>,
    raw: &'a GltfMaterial,
}

impl GltfAsset {
    /// Checks stock compatibility without consuming or cloning the mesh.
    /// Pass a primitive from this asset.
    pub fn validate_stock(&self, primitive: &GltfPrimitive) -> Result<(), StockConversionError> {
        let conversion = self.stock_conversion(primitive)?;
        let prep =
            conversion.prepare_strict(primitive, self.white_texture, self.required_extensions())?;
        if let Some((slot, mapping)) = prep.mapping {
            let vertices = primitive
                .mesh
                .lods()
                .iter()
                .flat_map(SceneMeshLod::vertices);
            for (vertex, &uv) in vertices.zip(
                primitive
                    .uv_set(mapping.set)
                    .expect("stock mapping validated"),
            ) {
                conversion.bake_vertex(vertex, uv, slot, mapping, prep.tangent)?;
            }
        }
        Ok(())
    }

    /// Converts one primitive and its material from this asset, cloning only the scene mesh.
    /// Texture handles in the returned material still refer to this asset's texture table.
    pub fn stock_primitive(
        &self,
        mesh_index: usize,
        primitive_index: usize,
    ) -> Result<(SceneMesh, SceneMaterial), StockConversionError> {
        let primitive = self
            .meshes
            .get(mesh_index)
            .and_then(|mesh| mesh.primitives.get(primitive_index))
            .ok_or_else(|| StockConversionError {
                material: None,
                material_index: None,
                slot: "primitive",
                reason: format!("mesh {mesh_index} has no primitive {primitive_index}"),
            })?;
        let conversion = self.stock_conversion(primitive)?;
        let prep =
            conversion.prepare_strict(primitive, self.white_texture, self.required_extensions())?;
        let uv = prep
            .mapping
            .and_then(|(_, mapping)| primitive.uv_set(mapping.set));
        conversion.bake(&prep, primitive.mesh.clone(), uv)
    }

    fn stock_conversion(
        &self,
        primitive: &GltfPrimitive,
    ) -> Result<Conversion<'_>, StockConversionError> {
        let raw = self
            .material(primitive.material)
            .ok_or_else(|| StockConversionError {
                material: None,
                material_index: primitive.material,
                slot: "material",
                reason: "primitive material is not in this asset".to_owned(),
            })?;
        Ok(Conversion {
            index: primitive.material,
            raw,
        })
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
        let prep = conversion.prepare_strict(&self, white_texture, &self.required_extensions)?;
        self.bake(&conversion, &prep)
    }

    /// Converts as stock while allowing unrepresentable material extensions.
    /// The last result lists the recognized material extensions whose shading is omitted.
    /// Unrepresentable core features or incompatible UV mappings still return errors.
    pub fn into_stock_lossy(
        self,
        material: &GltfMaterial,
        white_texture: Option<TextureHandle>,
    ) -> Result<(SceneMesh, SceneMaterial, Vec<&'static str>), StockConversionError> {
        let conversion = Conversion {
            index: self.material,
            raw: material,
        };
        let prep = conversion.prepare(&self, white_texture)?;
        let (mesh, material) = self.bake(&conversion, &prep)?;
        Ok((mesh, material, conversion.dropped_extensions().collect()))
    }

    fn bake(
        self,
        conversion: &Conversion<'_>,
        prep: &Prepared,
    ) -> Result<(SceneMesh, SceneMaterial), StockConversionError> {
        let uv = prep.mapping.and_then(|(_, mapping)| {
            select_uv(
                mapping.set,
                self.uv0.as_ref(),
                self.uv1.as_ref(),
                &self.extra_uvs,
            )
        });
        conversion.bake(prep, self.mesh, uv)
    }
}

#[derive(Clone, Copy)]
struct TangentTransform {
    u: DVec2,
    sign: f64,
}

impl TangentTransform {
    fn from_uv(transform: GltfTextureTransform) -> Option<Self> {
        let linear = transform.linear().as_dmat2();
        let det = linear.determinant();
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        // The first column of the inverse UV transform gives the new +U
        // derivative in the original basis. Its length disappears on normalization.
        Some(Self {
            u: DVec2::new(linear.y_axis.y, -linear.x_axis.y) * det.signum(),
            sign: det.signum(),
        })
    }

    fn apply(self, vertex: &SceneVertex) -> Option<[i64; 4]> {
        let [x, y, z, handedness] = vertex
            .tangent_micro?
            .map(|n| n.to_f64().expect("scene lanes fit f64"));
        let normal = DVec3::from_array(
            vertex
                .normal_micro
                .map(|n| n.to_f64().expect("scene lanes fit f64")),
        )
        .try_normalize()?;
        let tangent = DVec3::new(x, y, z);
        let tangent = (tangent - normal * normal.dot(tangent)).try_normalize()?;
        let bitangent = normal.cross(tangent) * handedness.signum();
        let transformed = (self.u.x * tangent + self.u.y * bitangent).try_normalize()?;
        Some(
            transformed
                .extend(self.sign * handedness.signum())
                .to_array()
                .map(|v| {
                    (v * 1_000_000.0)
                        .round()
                        .to_i64()
                        .expect("unit vector fits scene precision")
                }),
        )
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

    fn dropped_extensions(&self) -> impl Iterator<Item = &'static str> {
        let extensions = &self.raw.extensions;
        [
            ("KHR_materials_clearcoat", extensions.clearcoat.is_some()),
            (
                "KHR_materials_emissive_strength",
                extensions.emissive_strength.is_some(),
            ),
            ("KHR_materials_ior", extensions.ior.is_some()),
            ("KHR_materials_sheen", extensions.sheen.is_some()),
            ("KHR_materials_specular", extensions.specular.is_some()),
            (
                "KHR_materials_transmission",
                extensions.transmission.is_some(),
            ),
        ]
        .into_iter()
        .filter_map(|(name, present)| present.then_some(name))
    }

    fn prepare_strict(
        &self,
        primitive: &GltfPrimitive,
        white_texture: Option<TextureHandle>,
        required: &[String],
    ) -> Result<Prepared, StockConversionError> {
        if let Some(name) = self
            .dropped_extensions()
            .find(|name| required.iter().any(|ext| ext == name))
        {
            return Err(self.error(name, "required extension has no stock shading"));
        }
        self.prepare(primitive, white_texture)
    }

    fn bake(
        &self,
        prep: &Prepared,
        mut mesh: SceneMesh,
        uv: Option<&[[f32; 2]]>,
    ) -> Result<(SceneMesh, SceneMaterial), StockConversionError> {
        if let Some((slot, mapping)) = prep.mapping {
            for (vertex, &uv) in mesh
                .vertices_mut()
                .zip(uv.expect("stock mapping validated"))
            {
                let (coord, tangent) = self.bake_vertex(vertex, uv, slot, mapping, prep.tangent)?;
                vertex.texcoord_micro = coord;
                vertex.tangent_micro = tangent;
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
        tangent: Option<TangentTransform>,
    ) -> Result<([i64; 2], Option<[i64; 4]>), StockConversionError> {
        let coord = self.uv(mapping, uv, slot)?;
        let frame = match tangent {
            Some(tangent) if vertex.tangent_micro.is_some() => Some(
                tangent
                    .apply(vertex)
                    .ok_or_else(|| self.error(slot, "invalid authored tangent frame"))?,
            ),
            _ => vertex.tangent_micro,
        };
        Ok((coord, frame))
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
                tangent: None,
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
        let t = mapping.transform;
        let tangent = if primitive.authored_tangents
            && (t.rotation != 0.0 || t.scale.iter().any(|&s| s <= 0.0))
        {
            Some(TangentTransform::from_uv(t).ok_or_else(|| {
                self.error(slot, "UV mapping has no inverse for authored tangents")
            })?)
        } else {
            None
        };
        Ok(Prepared {
            material,
            mapping: Some((slot, mapping)),
            tangent,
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
