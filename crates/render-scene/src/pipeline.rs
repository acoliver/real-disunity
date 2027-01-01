//! Material pipeline keys and GPU uniform encoding.
use wgpu::Face;
mod channels;
use worldrunner_render_plan::{SceneAlphaMode, SceneMaterial};

use crate::shader;

/// Divisor turning governed micro units into the floats the shader reads.
const MICRO_SCALE: f32 = 1_000_000.0;

/// Size in bytes of the shader's `Material` uniform block.
pub const MATERIAL_UNIFORM_BYTES: usize = 576;

/// The fixed-function and shader-program state one material requires.
///
/// This is deliberately small and `Copy`: it is a map key, looked up once per
/// draw, and it names only the properties that cannot vary within a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PipelineKey {
    pub coverage: MaskCoverage,
    /// Selects the atlas shader family independently of alpha coverage.
    pub sampling: MaterialSampling,
    pub relief: bool,
    /// Whether the fragment shader discards texels below the alpha cutoff.
    pub masked: bool,
    /// Whether back faces are drawn rather than culled.
    pub double_sided: bool,
}

/// Raster winding is an instance property; the shader/material key stays unchanged.
const WINDING_OFFSET: usize = PipelineKey::ALL.len();

/// A shadow caster's index names its fragment stage as well: the indices below this are the
/// casters that run the coverage or alpha fragment stage, and the same indices plus this offset
/// are the casters with no fragment stage. Only opaque, non-impostor keys have the second form:
/// the two caster keys that differ in double-sidedness, in both windings. A caster context so has
/// at most twenty pipeline indices per material and vertex format, where it had sixteen. Forward
/// passes never use the offset.
const DEPTH_ONLY_OFFSET: usize = 2 * WINDING_OFFSET;

pub(crate) const fn with_winding(index: usize, mirrored: bool) -> usize {
    index % WINDING_OFFSET + if mirrored { WINDING_OFFSET } else { 0 }
}

pub(crate) const fn mirrored(index: usize) -> bool {
    index % DEPTH_ONLY_OFFSET >= WINDING_OFFSET
}

/// The caster index `index` names with its fragment stage removed, which keeps its winding.
pub(crate) const fn with_depth_only(index: usize) -> usize {
    index % DEPTH_ONLY_OFFSET + DEPTH_ONLY_OFFSET
}

/// Whether a caster index names the program without a fragment stage.
pub(crate) const fn depth_only(index: usize) -> bool {
    index >= DEPTH_ONLY_OFFSET
}

pub(crate) const fn material_key(index: usize) -> PipelineKey {
    PipelineKey::ALL[index % WINDING_OFFSET]
}

/// Compile-time sampling family for a material pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MaterialSampling {
    Surface,
    Impostor,
}

impl MaterialSampling {
    pub const fn is_impostor(self) -> bool {
        matches!(self, Self::Impostor)
    }
}

/// Masked coverage policy, specialized to hard cutoff for single-sample passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MaskCoverage {
    Cutoff,
    Multisample,
}

impl PipelineKey {
    pub const fn alpha_to_coverage(self, samples: u32) -> bool {
        self.masked && matches!(self.coverage, MaskCoverage::Multisample) && samples > 1
    }

    pub(crate) fn fragment_constants(self, samples: u32) -> [(&'static str, f64); 2] {
        [
            (
                "SCENE_ALPHA_TO_COVERAGE",
                f64::from(self.alpha_to_coverage(samples)),
            ),
            ("SCENE_IMPOSTOR", f64::from(self.sampling.is_impostor())),
        ]
    }

    /// Every pipeline this renderer can require, in a stable order.
    ///
    /// The stable indices address the shared material-variant cache. Variants
    /// compile on first use so unused relief shaders do not delay ordinary scenes.
    pub const ALL: [Self; 32] = Self::variants();

    const fn variants() -> [Self; 32] {
        let mut keys = [Self {
            sampling: MaterialSampling::Surface,
            relief: false,
            masked: false,
            double_sided: false,
            coverage: MaskCoverage::Cutoff,
        }; 32];
        let mut index = 0;
        while index < keys.len() {
            keys[index] = Self {
                sampling: if index & 16 != 0 {
                    MaterialSampling::Impostor
                } else {
                    MaterialSampling::Surface
                },
                relief: index & 4 != 0,
                masked: index & 2 != 0,
                double_sided: index & 1 != 0,
                coverage: if index & 8 != 0 {
                    MaskCoverage::Multisample
                } else {
                    MaskCoverage::Cutoff
                },
            };
            index += 1;
        }
        keys
    }

    /// Derives the pipeline state one governed material requires.
    #[must_use]
    pub fn from_material(material: &SceneMaterial) -> Self {
        Self {
            coverage: if material.alpha_to_coverage() {
                MaskCoverage::Multisample
            } else {
                MaskCoverage::Cutoff
            },
            sampling: if material.impostor().is_some() {
                MaterialSampling::Impostor
            } else {
                MaterialSampling::Surface
            },
            relief: material.impostor().is_some_and(|a| a.relief().is_some()),
            masked: matches!(material.alpha_mode(), SceneAlphaMode::Mask { .. }),
            double_sided: material.double_sided(),
        }
    }

    /// Returns this key's position in [`PipelineKey::ALL`].
    ///
    /// Callers hold their pipelines in an array built by mapping over `ALL`, so
    /// this arithmetic and that order have to agree. A test pins them together:
    /// were they to drift, every masked material would silently draw through
    /// the opaque pipeline, which discards nothing, and cutout foliage would
    /// render as opaque rectangles.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.sampling.is_impostor()) * 16
            + usize::from(self.coverage == MaskCoverage::Multisample) * 8
            + usize::from(self.relief) * 4
            + usize::from(self.masked) * 2
            + usize::from(self.double_sided)
    }

    #[must_use]
    pub const fn cull_mode(self) -> Option<Face> {
        if self.double_sided {
            None
        } else {
            Some(Face::Back)
        }
    }
}

/// The per-material numbers the shader reads, as distinct from pipeline state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialUniform {
    pub channels: worldrunner_render_plan::SceneMaterialChannels,
    pub fade_direction: worldrunner_render_plan::SceneFadeDirection,
    pub fade_coverage: worldrunner_render_plan::SceneFadeCoverage,
    pub fade_quantization: worldrunner_render_plan::SceneFadeQuantization,
    pub impostor: Option<worldrunner_render_plan::SceneImpostor>,
    pub normal_encoding: worldrunner_render_plan::SceneNormalEncoding,
    pub normal_y: worldrunner_render_plan::SceneNormalY,
    pub normal_scale_micro: u32,
    pub alpha_factor_micro: u32,
    pub translucency_micro: u32,
    pub surface_shading: worldrunner_render_plan::SceneSurfaceShading,
    pub specular_micro: u32,
    pub terrain_contact: Option<worldrunner_render_plan::SceneTerrainContact>,
    /// Alpha below which a masked fragment is discarded, in micro units.
    ///
    /// Zero for unmasked materials, where the shader never performs the test.
    pub alpha_cutoff_micro: u32,
    /// Roughness multiplier applied to the sampled map, in micro units.
    pub roughness_micro: u32,
    /// Metalness multiplier applied to the sampled map, in micro units.
    pub metalness_micro: u32,
    /// Which optional texture channels this material supplies.
    ///
    /// The shader cannot ask whether a binding is real, and an unbound slot
    /// samples as opaque black: an absent ambient-occlusion map would darken
    /// the surface to nothing rather than leave it unoccluded. So presence is
    /// stated here instead of inferred there.
    ///
    /// Non-texture bits are owned by [`Self::to_bytes`]: bit 4 encodes the
    /// presence of `emission_color`, bits 5, 7 and 8 the `surface_shading` choice,
    /// bit 6 a non-default `specular_micro` and the bits from 12 up its value. A
    /// stray copy of any of them in this field is stripped before encoding.
    pub texture_flags: u32,
    /// Independent emission colour and the sole source of the encoded presence bit.
    pub emission_color: Option<worldrunner_render_plan::SceneEmissionColor>,
    /// Optional scene material inputs encoded after the stock uniform prefix.
    pub features: Option<worldrunner_render_plan::SceneMaterialFeatures>,
}

impl MaterialUniform {
    /// Extracts the numeric material parameters from a governed material.
    #[must_use]
    pub fn from_material(material: &SceneMaterial) -> Self {
        let alpha_cutoff_micro = match material.alpha_mode() {
            SceneAlphaMode::Mask { cutoff_micro } => cutoff_micro,
            SceneAlphaMode::Opaque | SceneAlphaMode::Blend(_) => 0,
        };
        let mut texture_flags = 0;
        if material.normal().is_some() {
            texture_flags |= shader::FLAG_NORMAL;
        }
        if material.roughness_metallic().is_some() {
            texture_flags |= shader::FLAG_ROUGH_METAL;
        }
        if material.ambient_occlusion().is_some() {
            texture_flags |= shader::FLAG_AMBIENT_OCCLUSION;
        }
        if material.self_illumination().is_some() {
            texture_flags |= shader::FLAG_SELF_ILLUMINATION;
        }
        Self {
            channels: material.channels(),
            fade_direction: material.fade_direction(),
            fade_coverage: material.fade_coverage(),
            fade_quantization: material.fade_quantization(),
            impostor: material.impostor(),
            normal_encoding: material.normal_encoding(),
            normal_y: material.normal_y(),
            normal_scale_micro: material.normal_scale_micro(),
            alpha_factor_micro: material.alpha_factor_micro(),
            translucency_micro: material.translucency_micro(),
            surface_shading: material.surface_shading(),
            specular_micro: material.specular_micro(),
            terrain_contact: material.terrain_contact(),
            alpha_cutoff_micro,
            roughness_micro: material.roughness_micro(),
            metalness_micro: material.metalness_micro(),
            texture_flags,
            emission_color: material.emission_color(),
            features: material.features().copied(),
        }
    }

    /// Combines the texture bits with the ones the other fields own.
    fn flags(self) -> u32 {
        let owned = shader::FLAG_EMISSION_COLOR
            | shader::FLAG_SPECULAR_DISABLED
            | shader::FLAG_DIELECTRIC_SPECULAR
            | shader::FLAG_BURLEY_DIFFUSE
            | shader::FLAG_LAMBERT_DIFFUSE
            | (u32::MAX << shader::SPECULAR_SHIFT);
        let mut flags = self.texture_flags & !owned;
        if self.emission_color.is_some() {
            flags |= shader::FLAG_EMISSION_COLOR;
        }
        match self.surface_shading {
            worldrunner_render_plan::SceneSurfaceShading::Standard => {}
            worldrunner_render_plan::SceneSurfaceShading::LambertWithoutSpecular => {
                flags |= shader::FLAG_SPECULAR_DISABLED;
            }
            worldrunner_render_plan::SceneSurfaceShading::Burley => {
                flags |= shader::FLAG_BURLEY_DIFFUSE;
            }
            worldrunner_render_plan::SceneSurfaceShading::Lambert => {
                flags |= shader::FLAG_LAMBERT_DIFFUSE;
            }
        }
        // The default level keeps the stock bytes; others ride above the texture bits.
        if self.specular_micro != worldrunner_render_plan::SceneMaterial::DEFAULT_SPECULAR_MICRO {
            flags |=
                shader::FLAG_DIELECTRIC_SPECULAR | (self.specular_micro << shader::SPECULAR_SHIFT);
        }
        flags
    }

    /// Encodes the uniform in the layout the shader's `Material` struct declares.
    ///
    /// Hand-encoded because the workspace forbids `unsafe`, so there is no
    /// casting a struct to bytes. The scalars become floats here rather than in
    /// the shader so that the micro-unit convention stops at this boundary.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "governed material micro units are inside f32's exact integer range"
    )]
    pub fn to_bytes(self) -> [u8; MATERIAL_UNIFORM_BYTES] {
        let mut bytes = [0u8; MATERIAL_UNIFORM_BYTES];
        let alpha_cutoff = self.alpha_cutoff_micro as f32 / MICRO_SCALE;
        let roughness = self.roughness_micro as f32 / MICRO_SCALE;
        let metalness = self.metalness_micro as f32 / MICRO_SCALE;
        bytes[0..4].copy_from_slice(&alpha_cutoff.to_le_bytes());
        bytes[4..8].copy_from_slice(&roughness.to_le_bytes());
        bytes[8..12].copy_from_slice(&metalness.to_le_bytes());
        if let Some(color) = self.emission_color {
            for (slot, channel) in bytes[500..512].chunks_exact_mut(4).zip(color.channels()) {
                slot.copy_from_slice(&(channel as f32 / MICRO_SCALE).to_le_bytes());
            }
        }
        bytes[12..16].copy_from_slice(&self.flags().to_le_bytes());
        features::encode(&mut bytes, self.features.as_ref());
        features::encode_impostor(&mut bytes, self.impostor);
        features::encode_surface(&mut bytes, self.translucency_micro, self.terrain_contact);
        let scale = self.normal_scale_micro as f32 / MICRO_SCALE;
        bytes[72..76].copy_from_slice(&scale.to_le_bytes());
        let encoding =
            u32::from(self.normal_encoding == worldrunner_render_plan::SceneNormalEncoding::Rgb)
                | (u32::from(self.normal_y == worldrunner_render_plan::SceneNormalY::Down) << 1);
        bytes[76..80].copy_from_slice(&encoding.to_le_bytes());
        // A zero enable lane preserves the existing neutral uniform bytes.
        if self.alpha_factor_micro != 1_000_000 {
            let factor = self.alpha_factor_micro as f32 / MICRO_SCALE;
            bytes[320..324].copy_from_slice(&factor.to_le_bytes());
            bytes[324..328].copy_from_slice(&1.0_f32.to_le_bytes());
        }
        features::encode_fade(
            &mut bytes,
            self.fade_coverage,
            self.fade_quantization,
            self.fade_direction,
        );
        channels::encode(
            &mut bytes[448..512],
            self.channels,
            worldrunner_render_plan::SceneMaterialChannels::default(),
        );
        channels::encode(
            &mut bytes[512..576],
            self.impostor.map_or(
                worldrunner_render_plan::SceneMaterialChannels::PACKED_IMPOSTOR,
                worldrunner_render_plan::SceneImpostor::material_channels,
            ),
            worldrunner_render_plan::SceneMaterialChannels::PACKED_IMPOSTOR,
        );
        bytes
    }
}

pub(crate) mod features;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod policy_tests;
