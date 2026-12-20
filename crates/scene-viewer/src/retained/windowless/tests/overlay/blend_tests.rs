use super::{assert_blended_within_one, assert_half_blended};

const RED_BACKGROUND: [u8; 4] = [255, 0, 0, 255];
const GREEN_FOREGROUND: [f64; 3] = [0., 1., 0.];

#[test]
fn half_blend_accepts_only_adjacent_srgb_quantizations_and_exact_endpoints() {
    for red in [187, 188] {
        for green in [187, 188] {
            assert_half_blended(&[red, green, 0, 255], &RED_BACKGROUND, GREEN_FOREGROUND);
        }
    }
}

#[test]
fn half_blend_rejects_values_outside_the_analytical_range_in_every_channel() {
    for invalid in [
        [186, 188, 0, 255],
        [188, 186, 0, 255],
        [189, 188, 0, 255],
        [188, 189, 0, 255],
        [188, 188, 1, 255],
        [188, 188, 0, 254],
    ] {
        assert!(
            std::panic::catch_unwind(|| {
                assert_half_blended(&invalid, &RED_BACKGROUND, GREEN_FOREGROUND);
            })
            .is_err()
        );
    }
}

#[test]
fn draw_list_tolerance_accepts_one_byte_in_either_direction() {
    assert_blended_within_one(&[187, 189, 0, 255], [188, 188, 0, 255]);
    assert_blended_within_one(&[0, 255, 127, 254], [0, 255, 128, 255]);
}

#[test]
fn draw_list_tolerance_rejects_two_bytes_in_every_channel() {
    for channel in 0..4 {
        for actual in [126, 130] {
            let mut pixel = [128; 4];
            pixel[channel] = actual;
            assert!(
                std::panic::catch_unwind(|| assert_blended_within_one(&pixel, [128; 4])).is_err()
            );
        }
    }
}
