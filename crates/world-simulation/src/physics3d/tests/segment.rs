use super::bits;
use crate::physics3d::{COORDINATE_LIMIT, MIN_SEGMENT_AXIS, Physics3dError, Segment};
use glam::DVec3;

#[test]
fn segment_rejects_non_finite_endpoint_per_component() {
    for axis in 0..3 {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut point = DVec3::ZERO;
            point[axis] = bad;
            assert_eq!(
                Segment::try_new(point, DVec3::ONE),
                Err(Physics3dError::NonFiniteSegment),
                "start axis {axis} {bad}"
            );
            assert_eq!(
                Segment::try_new(DVec3::ONE, point),
                Err(Physics3dError::NonFiniteSegment),
                "end axis {axis} {bad}"
            );
        }
    }
}

#[test]
fn segment_endpoint_beyond_limit_is_out_of_range() {
    let beyond = COORDINATE_LIMIT.next_up();
    for axis in 0..3 {
        let mut far = DVec3::ZERO;
        far[axis] = beyond;
        assert_eq!(
            Segment::try_new(DVec3::ZERO, far),
            Err(Physics3dError::OutOfRange),
            "end axis {axis}"
        );
        assert_eq!(
            Segment::try_new(-far, DVec3::ZERO),
            Err(Physics3dError::OutOfRange),
            "start axis {axis}"
        );
    }
}

#[test]
fn segment_endpoint_exactly_at_negative_and_positive_limit_is_accepted() {
    let limit = DVec3::splat(COORDINATE_LIMIT);
    let across = Segment::try_new(-limit, limit).unwrap();
    assert_eq!(bits(across.start), bits(-limit));
    assert_eq!(bits(across.delta), bits(limit * 2.0));
}

#[test]
fn non_finite_is_reported_before_out_of_range() {
    let far = DVec3::new(COORDINATE_LIMIT * 2.0, 0.0, 0.0);
    let nan = DVec3::new(0.0, f64::NAN, 0.0);
    assert_eq!(
        Segment::try_new(far, nan),
        Err(Physics3dError::NonFiniteSegment)
    );
}

#[test]
fn zero_length_segment_is_degenerate() {
    let point = DVec3::new(3.0, -4.0, 5.0);
    assert_eq!(
        Segment::try_new(point, point),
        Err(Physics3dError::DegenerateSegment)
    );
}

#[test]
fn segment_below_min_axis_on_every_axis_is_degenerate() {
    let short = DVec3::splat(MIN_SEGMENT_AXIS.next_down());
    assert_eq!(
        Segment::try_new(DVec3::ZERO, short),
        Err(Physics3dError::DegenerateSegment)
    );
    assert_eq!(
        Segment::try_new(short, DVec3::ZERO),
        Err(Physics3dError::DegenerateSegment)
    );
}

#[test]
fn segment_at_min_axis_on_one_axis_is_accepted() {
    for axis in 0..3 {
        let mut end = DVec3::ZERO;
        end[axis] = -MIN_SEGMENT_AXIS;
        let segment = Segment::try_new(DVec3::ZERO, end).unwrap();
        assert_eq!(bits(segment.delta), bits(end), "axis {axis}");
    }
}

#[test]
fn small_and_negative_zero_components_are_stored_as_positive_zero() {
    let subnormal = f64::MIN_POSITIVE / 4.0;
    assert!(subnormal.is_subnormal());
    let just_below = MIN_SEGMENT_AXIS.next_down();
    let small = Segment::try_new(DVec3::ZERO, DVec3::new(subnormal, 10.0, -just_below)).unwrap();
    assert_eq!(bits(small.delta), bits(DVec3::new(0.0, 10.0, 0.0)));

    // (-0.0) - (+0.0) is -0.0, so this delta has a negative zero on y.
    let end = DVec3::new(5.0, -0.0, 0.0);
    assert!((end - DVec3::ZERO).y.is_sign_negative());
    let flat = Segment::try_new(DVec3::ZERO, end).unwrap();
    assert_eq!(bits(flat.delta), bits(DVec3::new(5.0, 0.0, 0.0)));

    let kept = Segment::try_new(DVec3::ZERO, DVec3::new(1.0, MIN_SEGMENT_AXIS, 0.0)).unwrap();
    assert_eq!(kept.delta.y.to_bits(), MIN_SEGMENT_AXIS.to_bits());
}
