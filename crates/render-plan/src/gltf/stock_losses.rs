use gltf::texture::{MagFilter, MinFilter, WrappingMode};

use crate::SceneEmissionColor;

use super::{GltfMaterial, GltfPrimitive, GltfSampler, GltfTextureBinding, materials::millionths};

/// A feature omitted or approximated by lossy stock conversion. The slot is a glTF field or semantic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StockLoss {
    VertexColors {
        slot: &'static str,
    },
    Sampler {
        slot: &'static str,
    },
    /// At least one effective emissive channel exceeds the stock range.
    ClampedEmission,
    TexturedEmission {
        slot: &'static str,
    },
    OcclusionStrength {
        slot: &'static str,
    },
    RegeneratedTangents,
    /// The stock renderer negates only the geometric normal on a back face,
    /// so a double-sided normal-mapped material shades its back faces with a
    /// (T, -B, -N) frame instead of the (-T, -B, -N) frame glTF requires.
    BackFaceTangents,
    /// The file has no authored tangents for a normal-mapped primitive, so
    /// the loader generated a tangent basis. Strict does not check the authoring algorithm.
    GeneratedTangents,
    ClampedNormalScale,
    NormalScaleRoundsToZero,
    FullyMasked,
    /// Stock rounding changes coverage for at least one possible RGBA8 texel alpha.
    MaskCoverage,
    Extension {
        slot: &'static str,
    },
    /// Index into the material's `extensions.unrecognized` table.
    UnrecognizedExtension {
        index: usize,
    },
}

impl std::fmt::Display for StockLoss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnrecognizedExtension { index } => {
                write!(f, "{}[{index}]: {}", self.slot(), self.reason())
            }
            _ => write!(f, "{}: {}", self.slot(), self.reason()),
        }
    }
}

impl StockLoss {
    pub(super) const fn reason(self) -> &'static str {
        match self {
            Self::VertexColors { .. } => "non-white vertex colours",
            Self::Sampler { .. } => {
                "sampler differs from repeat with trilinear minification and linear magnification"
            }
            Self::ClampedEmission => "stock clamps effective emission to 64.0 per channel",
            Self::TexturedEmission { .. } => "stock emission uses only the texture’s red channel",
            Self::OcclusionStrength { .. } => "stock samples occlusion at full strength",
            Self::RegeneratedTangents => "stock UV mapping requires replacing authored tangents",
            Self::BackFaceTangents => {
                "stock shades back faces of a double-sided normal map with the wrong tangent frame"
            }
            Self::GeneratedTangents => {
                "the normal texture uses a generated tangent basis instead of tangents authored in the file"
            }
            Self::ClampedNormalScale => "stock clamps normal scale to 0..=4",
            Self::NormalScaleRoundsToZero => "a nonzero normal scale rounds to zero",
            Self::FullyMasked => "stock uses zero alpha for a cutoff above one",
            Self::MaskCoverage => "stock rounding changes alpha mask coverage",
            Self::Extension { .. } | Self::UnrecognizedExtension { .. } => {
                "extension has no stock shading"
            }
        }
    }

    pub const fn slot(self) -> &'static str {
        match self {
            Self::VertexColors { slot }
            | Self::Sampler { slot }
            | Self::TexturedEmission { slot }
            | Self::OcclusionStrength { slot }
            | Self::Extension { slot } => slot,
            Self::RegeneratedTangents | Self::GeneratedTangents => "TANGENT",
            Self::ClampedEmission => "emissiveStrength",
            Self::BackFaceTangents => "normalTexture",
            Self::ClampedNormalScale | Self::NormalScaleRoundsToZero => "normalTexture.scale",
            Self::FullyMasked | Self::MaskCoverage => "alphaCutoff",
            Self::UnrecognizedExtension { .. } => "extensions",
        }
    }
}

/// The stock stores factors in millionths, so a difference below that
/// precision is not reported: compare the rounded values, not the bits.
fn differs_in_millionths(value: f64, canonical: f64) -> bool {
    millionths(value).to_bits() != millionths(canonical).to_bits()
}

/// `normal` is the stock-effective normal binding: the lossy path decides it
/// after clamping and rounding the scale, so a clamped-to-zero map is absent
/// here too and carries no back-face or generated-tangent loss.
pub(super) fn core_losses<'a>(
    raw: &'a GltfMaterial,
    primitive: &GltfPrimitive,
    normal: Option<GltfTextureBinding>,
) -> impl Iterator<Item = StockLoss> + 'a {
    let back_face = (raw.double_sided && normal.is_some()).then_some(StockLoss::BackFaceTangents);
    let generated =
        (!primitive.authored_tangents && normal.is_some() && primitive.generated_mapping.is_some())
            .then_some(StockLoss::GeneratedTangents);
    let colors = primitive.colors.as_ref().is_some_and(|colors| {
        colors
            .iter()
            .any(|rgba| rgba.map(f32::to_bits) != [1.0_f32.to_bits(); 4])
    });
    let occlusion =
        raw.active_occlusion().is_some() && differs_in_millionths(raw.occlusion_strength(), 1.0);
    [
        back_face,
        occlusion.then_some(StockLoss::OcclusionStrength {
            slot: "occlusionTexture.strength",
        }),
        colors.then_some(StockLoss::VertexColors { slot: "COLOR_0" }),
        raw.active_emissive()
            .is_some()
            .then_some(StockLoss::TexturedEmission {
                slot: "emissiveTexture",
            }),
    ]
    .into_iter()
    .flatten()
    .chain(
        raw.stock_bindings_with(normal)
            .filter_map(|(slot, binding)| {
                (!stock_sampler(binding.sampler)).then_some(StockLoss::Sampler { slot })
            }),
    )
    .chain(generated)
}

fn stock_sampler(s: GltfSampler) -> bool {
    s.wrap_s == WrappingMode::Repeat
        && s.wrap_t == WrappingMode::Repeat
        && matches!(s.mag_filter, None | Some(MagFilter::Linear))
        && matches!(s.min_filter, None | Some(MinFilter::LinearMipmapLinear))
}

pub(super) fn emission_loss(raw: &GltfMaterial) -> Option<StockLoss> {
    let max = f64::from(SceneEmissionColor::MAX_CHANNEL_MICRO) / 1_000_000.0;
    raw.effective_emissive()
        .into_iter()
        .any(|channel| channel > max)
        .then_some(StockLoss::ClampedEmission)
}

pub(super) fn extension_losses(raw: &GltfMaterial) -> impl Iterator<Item = StockLoss> + '_ {
    let ext = &raw.extensions;
    let factors = &raw.precision.extension;
    let nonunit = |factor: f64| differs_in_millionths(factor, 1.0);
    [
        (
            "KHR_materials_clearcoat",
            ext.clearcoat
                .as_ref()
                .is_some_and(|c| differs_in_millionths(factors.clearcoat.current(c.factor), 0.0)),
        ),
        (
            "KHR_materials_ior",
            ext.ior
                .is_some_and(|ior| differs_in_millionths(factors.ior.current(ior), 1.5)),
        ),
        (
            "KHR_materials_sheen",
            ext.sheen.as_ref().is_some_and(|s| {
                s.color
                    .into_iter()
                    .zip(factors.sheen_color)
                    .any(|(value, f)| differs_in_millionths(f.current(value), 0.0))
            }),
        ),
        (
            "KHR_materials_specular",
            ext.specular.as_ref().is_some_and(|s| {
                nonunit(factors.specular.current(s.factor))
                    || s.color
                        .into_iter()
                        .zip(factors.specular_color)
                        .any(|(value, f)| nonunit(f.current(value)))
                    || s.texture.is_some()
                    || s.color_texture.is_some()
            }),
        ),
        (
            "KHR_materials_transmission",
            ext.transmission.as_ref().is_some_and(|t| {
                differs_in_millionths(factors.transmission.current(t.factor), 0.0)
            }),
        ),
        (
            "KHR_materials_volume",
            ext.volume.as_ref().is_some_and(|volume| {
                differs_in_millionths(
                    factors.volume_thickness.current(volume.thickness_factor),
                    0.0,
                )
            }),
        ),
    ]
    .into_iter()
    .filter_map(|(slot, active)| active.then_some(StockLoss::Extension { slot }))
    .chain((0..ext.unrecognized.len()).map(|index| StockLoss::UnrecognizedExtension { index }))
}
