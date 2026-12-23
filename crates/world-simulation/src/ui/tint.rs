//! The tint a canvas renderer's quads are drawn with. Authored colours and alphas stay as stored;
//! drawing converts them to values the renderer accepts: finite non-negative RGB (above 1 is a
//! brightening) and alpha in 0 through 1. NaN becomes 0.

/// The largest drawn RGB factor: the largest half-float. It keeps HDR brightening while the
/// sRGB decode (a 2.4 power) of the factor stays finite in `f32`.
pub const MAX_RGB: f32 = 65504.;

/// One RGB factor: NaN and negatives become 0, anything above [`MAX_RGB`] becomes [`MAX_RGB`].
pub fn channel(value: f32) -> f32 {
    if value.is_nan() {
        0.
    } else {
        value.clamp(0., MAX_RGB)
    }
}

/// One alpha factor, clamped to 0 through 1; NaN becomes 0.
pub fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.
    } else {
        value.clamp(0., 1.)
    }
}

/// `tint` times `color`, each factor converted first so a product of two out-of-range values
/// cannot land in range by accident, and the RGB product bounded again.
pub fn modulate(tint: [f32; 4], color: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| {
        if i == 3 {
            unit(tint[i]) * unit(color[i])
        } else {
            channel(channel(tint[i]) * channel(color[i]))
        }
    })
}
