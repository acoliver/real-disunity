use crate::cas_reference::Image;

pub(super) fn scene(size: [i32; 2]) -> Image {
    Image::from_fn(size, |x, y| match (x, y) {
        (2, 3) => [65_504.0, f32::NAN, f32::NEG_INFINITY, 0.5],
        (6, 3) => [f32::NEG_INFINITY, f32::NAN, 80_000.0, 0.75],
        (10, 3) => [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 1.0],
        _ => [0.5, 0.25, 0.125, 0.5],
    })
}

/// What the pre-filter inputs to the main formulas should be after the scene read cap and the
/// existing invalid-channel cleanup. The alternate channels also catch a vector-wide clamp.
pub(super) fn capped(size: [i32; 2]) -> Image {
    Image::from_fn(size, |x, y| match (x, y) {
        (2, 3) => [65_504.0, 0.0, 0.0, 0.5],
        (6, 3) => [0.0, 0.0, 65_504.0, 0.75],
        (10, 3) => [65_504.0, 0.0, 0.0, 1.0],
        _ => [0.5, 0.25, 0.125, 0.5],
    })
}

pub(super) fn bytes32(image: &Image) -> Vec<u8> {
    image
        .pixels
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}
