use super::*;

#[test]
fn rounded_byte_matches_literal_boundaries() {
    let cases = [
        (f64::NAN, 0),
        (f64::NEG_INFINITY, 0),
        (f64::INFINITY, 255),
        (0.0, 0),
        (-0.0, 0),
        (0.499_999_999_999_999_94, 0),
        (0.5, 1),
        (-0.5, 0),
        (1.5, 2),
        (-1.5, 0),
        (254.49, 254),
        (254.5, 255),
        (255.0, 255),
        (300.0, 255),
    ];
    for (value, expected) in cases {
        assert_eq!(rounded_byte(value), expected, "value {value}");
    }
}

#[test]
fn fixed_point_matches_literal_boundaries() {
    let cases = [
        (f64::NAN, 0),
        (f64::NEG_INFINITY, i32::MIN),
        (f64::INFINITY, i32::MAX),
        (0.0, 0),
        (-0.0, 0),
        (0.499_999_999_999_999_94, 0),
        (0.5, 1),
        (-0.5, -1),
        (1.5, 2),
        (-1.5, -2),
        (254.49, 254),
        (254.5, 255),
        (255.0, 255),
        (300.0, 300),
        (f64::from(i32::MIN), i32::MIN),
        (f64::from(i32::MAX), i32::MAX),
        (f64::from(i32::MIN) - 1.0, i32::MIN),
        (f64::from(i32::MAX) + 1.0, i32::MAX),
    ];
    for (value, expected) in cases {
        assert_eq!(fixed_point(value), expected, "value {value}");
    }
}
