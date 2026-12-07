use gltf::texture::{MagFilter, MinFilter, WrappingMode};

use super::{GltfMaterial, GltfPrimitive, GltfSampler};

/// A feature omitted or approximated by lossy stock conversion. The slot is a glTF field or semantic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StockLoss {
    VertexColors {
        slot: &'static str,
    },
    Sampler {
        slot: &'static str,
    },
    UntexturedEmission {
        slot: &'static str,
    },
    TexturedEmission {
        slot: &'static str,
    },
    ColoredEmission {
        slot: &'static str,
    },
    OcclusionStrength {
        slot: &'static str,
    },
    RegeneratedTangents,
    /// Stock uses the wrong tangent frame on the back of a double-sided normal map.
    BackFaceTangents,
    ClampedNormalScale,
    FullyMasked,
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
            Self::UntexturedEmission { .. } => "nonzero emission without an emissive texture",
            Self::TexturedEmission { .. } => {
                "stock emission modulates albedo with one texture channel"
            }
            Self::ColoredEmission { .. } => "non-grey emissive factor",
            Self::OcclusionStrength { .. } => "stock samples occlusion at full strength",
            Self::RegeneratedTangents => "stock UV mapping requires replacing authored tangents",
            Self::BackFaceTangents => {
                "stock shades back faces of a double-sided normal map with the wrong tangent frame"
            }
            Self::ClampedNormalScale => "stock clamps normal scale to 0..=4",
            Self::FullyMasked => "stock uses zero alpha for a cutoff above one",
            Self::Extension { .. } | Self::UnrecognizedExtension { .. } => {
                "extension has no stock shading"
            }
        }
    }

    pub const fn slot(self) -> &'static str {
        match self {
            Self::VertexColors { slot }
            | Self::Sampler { slot }
            | Self::UntexturedEmission { slot }
            | Self::TexturedEmission { slot }
            | Self::ColoredEmission { slot }
            | Self::OcclusionStrength { slot }
            | Self::Extension { slot } => slot,
            Self::RegeneratedTangents => "TANGENT",
            Self::BackFaceTangents => "normalTexture",
            Self::ClampedNormalScale => "normalTexture.scale",
            Self::FullyMasked => "alphaCutoff",
            Self::UnrecognizedExtension { .. } => "extensions",
        }
    }
}

pub(super) fn core_losses<'a>(
    raw: &'a GltfMaterial,
    primitive: &GltfPrimitive,
) -> impl Iterator<Item = StockLoss> + 'a {
    let back_face = (raw.double_sided && raw.normal.is_some() && raw.normal_scale != 0.0)
        .then_some(StockLoss::BackFaceTangents);
    let colors = primitive.colors.as_ref().is_some_and(|colors| {
        colors
            .iter()
            .any(|rgba| rgba.map(f32::to_bits) != [1.0_f32.to_bits(); 4])
    });
    let emissive = raw.active_emissive();
    let factor = raw.effective_emissive();
    let active = factor.iter().any(|&c| c > 0.0);
    let [r, g, b] = factor;
    let non_grey = r.to_bits() != g.to_bits() || g.to_bits() != b.to_bits();
    [
        back_face,
        (raw.active_occlusion().is_some() && raw.occlusion_strength < 1.0).then_some(
            StockLoss::OcclusionStrength {
                slot: "occlusionTexture.strength",
            },
        ),
        colors.then_some(StockLoss::VertexColors { slot: "COLOR_0" }),
        (active && emissive.is_none()).then_some(StockLoss::UntexturedEmission {
            slot: "emissiveFactor",
        }),
        (active && non_grey).then_some(StockLoss::ColoredEmission {
            slot: "emissiveFactor",
        }),
        emissive.is_some().then_some(StockLoss::TexturedEmission {
            slot: "emissiveTexture",
        }),
    ]
    .into_iter()
    .flatten()
    .chain(raw.stock_bindings().filter_map(|(slot, binding)| {
        (!stock_sampler(binding.sampler)).then_some(StockLoss::Sampler { slot })
    }))
}

fn stock_sampler(s: GltfSampler) -> bool {
    s.wrap_s == WrappingMode::Repeat
        && s.wrap_t == WrappingMode::Repeat
        && matches!(s.mag_filter, None | Some(MagFilter::Linear))
        && matches!(s.min_filter, None | Some(MinFilter::LinearMipmapLinear))
}

pub(super) fn extension_losses(raw: &GltfMaterial) -> impl Iterator<Item = StockLoss> + '_ {
    let ext = &raw.extensions;
    let nonunit = |factor: f32| factor.to_bits() != 1.0_f32.to_bits();
    [
        (
            "KHR_materials_clearcoat",
            ext.clearcoat.as_ref().is_some_and(|c| c.factor > 0.0),
        ),
        // Zero effective emission is represented by omitting emission entirely.
        (
            "KHR_materials_emissive_strength",
            ext.emissive_strength.is_some_and(nonunit)
                && raw.effective_emissive().iter().any(|&c| c > 0.0),
        ),
        (
            "KHR_materials_ior",
            ext.ior
                .is_some_and(|ior| ior.to_bits() != 1.5_f32.to_bits()),
        ),
        (
            "KHR_materials_sheen",
            ext.sheen
                .as_ref()
                .is_some_and(|s| s.color.iter().any(|&c| c > 0.0)),
        ),
        (
            "KHR_materials_specular",
            ext.specular.as_ref().is_some_and(|s| {
                nonunit(s.factor)
                    || s.color.into_iter().any(nonunit)
                    || s.texture.is_some()
                    || s.color_texture.is_some()
            }),
        ),
        (
            "KHR_materials_transmission",
            ext.transmission.as_ref().is_some_and(|t| t.factor > 0.0),
        ),
    ]
    .into_iter()
    .filter_map(|(slot, active)| active.then_some(StockLoss::Extension { slot }))
    .chain((0..ext.unrecognized.len()).map(|index| StockLoss::UnrecognizedExtension { index }))
}
