use super::{Box3, COORDINATE_LIMIT, Physics3dError};
use glam::{DVec3, Vec3};

fn bits(v: DVec3) -> [u64; 3] {
    v.to_array().map(f64::to_bits)
}

#[test]
fn box_rejects_nan_and_infinity_per_component() {
    for axis in 0..3 {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut corner = DVec3::ZERO;
            corner[axis] = bad;
            assert_eq!(
                Box3::try_from_min_max(corner, DVec3::ONE),
                Err(Physics3dError::NonFiniteBox),
                "min axis {axis} {bad}"
            );
            assert_eq!(
                Box3::try_from_min_max(-DVec3::ONE, corner),
                Err(Physics3dError::NonFiniteBox),
                "max axis {axis} {bad}"
            );
        }
    }
}

#[test]
fn box_rejects_min_above_max_per_axis() {
    for axis in 0..3 {
        let mut max = DVec3::ONE;
        max[axis] = -0.5;
        assert_eq!(
            Box3::try_from_min_max(DVec3::ZERO, max),
            Err(Physics3dError::InvertedBox),
            "axis {axis}"
        );
    }
}

#[test]
fn box_accepts_min_equal_to_max() {
    let point = DVec3::new(1.5, -2.0, 3.25);
    let flat = Box3::try_from_min_max(point, point).unwrap();
    assert_eq!(bits(flat.center), bits(point));
    assert_eq!(bits(flat.half_extents), bits(DVec3::ZERO));
}

#[test]
fn box_rejects_corner_beyond_coordinate_limit() {
    let beyond = COORDINATE_LIMIT.next_up();
    for axis in 0..3 {
        let mut far = DVec3::ZERO;
        far[axis] = beyond;
        assert_eq!(
            Box3::try_from_min_max(DVec3::ZERO, far),
            Err(Physics3dError::OutOfRange),
            "max axis {axis}"
        );
        assert_eq!(
            Box3::try_from_min_max(-far, DVec3::ZERO),
            Err(Physics3dError::OutOfRange),
            "min axis {axis}"
        );
    }
}

#[test]
fn box_accepts_corner_exactly_at_positive_and_negative_coordinate_limit() {
    let limit = DVec3::splat(COORDINATE_LIMIT);
    let whole = Box3::try_from_min_max(-limit, limit).unwrap();
    assert_eq!(bits(whole.center), bits(DVec3::ZERO));
    assert_eq!(bits(whole.half_extents), bits(limit));
}

#[test]
fn box_from_widened_f32_corners_stores_exact_centre_and_half_extents() {
    // Ship-scale f32 corners whose exponents differ by little: the sums and
    // differences are exact in f64, so centre and half extents are exact.
    let min = Vec3::new(-3.1, 0.15, 12.7).as_dvec3();
    let max = Vec3::new(4.9, 2.85, 14.03).as_dvec3();
    let shape = Box3::try_from_min_max(min, max).unwrap();
    for axis in 0..3 {
        assert_eq!(
            (shape.center[axis] - shape.half_extents[axis]).to_bits(),
            min[axis].to_bits(),
            "min axis {axis}"
        );
        assert_eq!(
            (shape.center[axis] + shape.half_extents[axis]).to_bits(),
            max[axis].to_bits(),
            "max axis {axis}"
        );
    }
}

#[test]
fn box_with_inexact_centre_queries_one_ulp_beyond_its_corner() {
    // At 2^39 one ulp is 2^-13. The sum 2^40 + 3 * 2^-13 lies halfway between two f64
    // values at 2^40 and rounds to even, so the stored centre is 2^39 + 2^-12, and
    // c + h = 2^39 + 3.5 * 2^-13 rounds to even again, one ulp above max.
    let ulp = 2.0_f64.powi(-13);
    let base = 2.0_f64.powi(39);
    let min = DVec3::new(base, 0.0, 0.0);
    let max = DVec3::new(base + 3.0 * ulp, 1.0, 1.0);
    let shape = Box3::try_from_min_max(min, max).unwrap();
    let low = shape.center.x - shape.half_extents.x;
    let high = shape.center.x + shape.half_extents.x;
    assert_eq!(low.to_bits(), min.x.to_bits());
    assert_eq!(high.to_bits(), max.x.next_up().to_bits());
}

#[test]
fn box_with_small_and_large_corners_can_stop_short_of_its_max() {
    // 2^-60 is far below one ulp of 1, so min + max rounds to -1 and max - min to 1:
    // c = -0.5, h = 0.5 and c + h = 0, short of max.
    let tiny = 2.0_f64.powi(-60);
    let shape =
        Box3::try_from_min_max(DVec3::new(-1.0, 0.0, 0.0), DVec3::new(tiny, 1.0, 1.0)).unwrap();
    let low = shape.center.x - shape.half_extents.x;
    let high = shape.center.x + shape.half_extents.x;
    assert_eq!(low.to_bits(), (-1.0_f64).to_bits());
    assert_eq!(high.to_bits(), 0.0_f64.to_bits());
}
