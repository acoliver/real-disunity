use gltf::texture::{MagFilter, MinFilter, WrappingMode};

use super::{GltfMaterial, GltfPrimitive, GltfSampler, GltfTextureBinding};

/// A feature omitted by lossy stock conversion. The slot is a glTF field or semantic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StockLoss {
    VertexColors { slot: &'static str },
    Sampler { slot: &'static str },
    UntexturedEmission { slot: &'static str },
    TexturedEmission { slot: &'static str },
    ColoredEmission { slot: &'static str },
    Extension { slot: &'static str },
}

impl std::fmt::Display for StockLoss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.slot(), self.reason())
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
            Self::Extension { .. } => "extension has no stock shading",
        }
    }

    pub const fn slot(self) -> &'static str {
        match self {
            Self::VertexColors { slot }
            | Self::Sampler { slot }
            | Self::UntexturedEmission { slot }
            | Self::TexturedEmission { slot }
            | Self::ColoredEmission { slot }
            | Self::Extension { slot } => slot,
        }
    }
}

pub(super) fn core_losses<'a>(
    raw: &'a GltfMaterial,
    primitive: &GltfPrimitive,
    emissive: Option<GltfTextureBinding>,
) -> impl Iterator<Item = StockLoss> + 'a {
    let colors = primitive.colors.as_ref().is_some_and(|colors| {
        colors
            .iter()
            .any(|rgba| rgba.map(f32::to_bits) != [1.0_f32.to_bits(); 4])
    });
    let factor = raw.effective_emissive();
    let active = factor.iter().any(|&c| c > 0.0);
    let [r, g, b] = factor;
    let non_grey = r.to_bits() != g.to_bits() || g.to_bits() != b.to_bits();
    [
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
    .chain(raw.core_bindings(emissive).filter_map(|(slot, binding)| {
        (!stock_sampler(binding.sampler)).then_some(StockLoss::Sampler { slot })
    }))
}

fn stock_sampler(s: GltfSampler) -> bool {
    s.wrap_s == WrappingMode::Repeat
        && s.wrap_t == WrappingMode::Repeat
        && matches!(s.mag_filter, None | Some(MagFilter::Linear))
        && matches!(s.min_filter, None | Some(MinFilter::LinearMipmapLinear))
}
