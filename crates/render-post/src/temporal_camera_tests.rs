//! Byte layout of the temporal camera block.
use crate::{TEMPORAL_CAMERA_BYTES, TaaUniform, TemporalCamera};

fn camera() -> TemporalCamera {
    let mut reprojection = [[0.0; 4]; 4];
    for (column, row) in reprojection.iter_mut().zip(0..) {
        for (value, lane) in column.iter_mut().zip(0..) {
            *value = f64::from(column_major_marker(row, lane));
        }
    }
    TemporalCamera {
        reprojection,
        depth_terms: [1.25, -0.5],
        valid: true,
    }
}

fn column_major_marker(column: i32, row: i32) -> i32 {
    10 * column + row
}

#[test]
fn an_unusable_camera_uploads_as_no_camera() {
    let none = [0; TEMPORAL_CAMERA_BYTES];
    assert_eq!(TemporalCamera::NONE.to_bytes(), none);
    let invalid = TemporalCamera {
        valid: false,
        ..camera()
    };
    assert_eq!(invalid.to_bytes(), none);
    let mut nan = camera();
    nan.reprojection[2][1] = f64::NAN;
    assert_eq!(nan.to_bytes(), none);
    let mut overflow = camera();
    overflow.reprojection[0][0] = 1e300;
    assert_eq!(overflow.to_bytes(), none);
    let mut terms = camera();
    terms.depth_terms[1] = f64::INFINITY;
    assert_eq!(terms.to_bytes(), none);
}

#[test]
fn the_camera_is_read_off_the_native_taa_block() {
    let native = TaaUniform {
        reprojection: camera().reprojection,
        jitter_pixels: [0.25, -0.25],
        history_valid: true,
        depth_terms: [1.25, -0.5],
    };
    assert_eq!(TemporalCamera::from(&native), camera());
    let reset = TaaUniform {
        history_valid: false,
        ..native
    };
    assert_eq!(TemporalCamera::from(&reset).to_bytes(), [0; 80]);
}
