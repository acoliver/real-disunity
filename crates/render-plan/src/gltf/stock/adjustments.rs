use super::{GltfAlphaMode, GltfMaterial, GltfTextureBinding, StockLoss, millionths};

pub(super) const MAX_NORMAL_SCALE: f64 = 4.0;

#[derive(Clone, Copy)]
pub(super) struct FactorAdjustments {
    pub(super) normal_scale: Option<f64>,
    pub(super) fully_masked: bool,
}

impl FactorAdjustments {
    pub(super) const NONE: Self = Self {
        normal_scale: None,
        fully_masked: false,
    };

    pub(super) fn for_lossy(raw: &GltfMaterial) -> Self {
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
    pub(super) fn effective_normal(self, raw: &GltfMaterial) -> Option<GltfTextureBinding> {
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

    pub(super) fn losses(self) -> impl Iterator<Item = StockLoss> {
        [
            self.normal_scale.map(|_| StockLoss::ClampedNormalScale),
            self.fully_masked.then_some(StockLoss::FullyMasked),
        ]
        .into_iter()
        .flatten()
    }
}
