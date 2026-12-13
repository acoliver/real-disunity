use super::support::{Rig, pixel, table};
use worldrunner_render_plan::{
    SceneContourBlend, SceneContourFill, SceneContourStyle, SceneContours,
};

fn display(linear: f64) -> f64 {
    if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

fn pattern(x: i32, y: i32) -> [f64; 4] {
    [
        display(f64::from(x) / 32.0),
        display(f64::from(y) / 32.0),
        display(f64::from(x + y) / 64.0),
        f64::from(y + 1) / 32.0,
    ]
}

fn expected_pixel(actual: [u8; 4], expected: [f64; 4]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!(
            (f64::from(actual) - expected * 255.0).abs() <= 1.0,
            "actual={actual}, expected={expected}"
        );
    }
}

#[test]
fn gpu_contour_fractional_display_blends_preserve_nonuniform_alpha() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [32, 24], [32, 24], 1);
    rig.source_pattern = true;
    for blend in [SceneContourBlend::AlphaOver, SceneContourBlend::Additive] {
        let colour = [0.8, 0.2, 0.6];
        rig.activate(
            &device,
            &table(SceneContourStyle {
                size_micro: 3_000_000,
                color_micro: [800_000, 200_000, 600_000, 250_000],
                blend,
                ..Default::default()
            }),
        );
        let pixels = rig.draw(&device, &queue, 123, [0.0; 2]);
        let mut expected = pattern(7, 12);
        for c in 0..3 {
            expected[c] = match blend {
                SceneContourBlend::AlphaOver => 0.75 * expected[c] + 0.25 * colour[c],
                SceneContourBlend::Additive => expected[c] + 0.25 * colour[c],
            };
        }
        expected_pixel(pixel(&pixels, 32, 7, 12), expected);
        expected_pixel(pixel(&pixels, 32, 16, 12), pattern(16, 12));
    }
}

#[test]
fn gpu_contour_nonzero_jitter_maps_reduced_mask_at_every_output_pixel() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [16, 12], [32, 24], 1);
    rig.activate(
        &device,
        &table(SceneContourStyle {
            size_micro: 0,
            fill: Some(SceneContourFill {
                filler_color_micro: [0, 1_000_000, 0, 1_000_000],
                effect_strength_micro: 1_000_000,
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    let pixels = rig.draw(&device, &queue, 123, [0.75, -0.75]);
    for y in 0..24 {
        for x in 0..32 {
            let mx = (f64::from(x).midpoint(0.5) + 0.75).floor();
            let my = (f64::from(y).midpoint(0.5) - 0.75).floor();
            let inside = (4.0..12.0).contains(&mx) && (3.0..9.0).contains(&my);
            assert_eq!(
                pixel(&pixels, 32, x, y),
                if inside {
                    [0, 255, 0, 255]
                } else {
                    [0, 0, 0, 255]
                },
                "mapped pixel {x},{y}"
            );
        }
    }
}

#[test]
fn gpu_contour_inner_band_merges_same_id_and_separates_touching_ids() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [32, 24], [32, 24], 1);
    let style = SceneContourStyle {
        size_micro: 0,
        fill: Some(SceneContourFill {
            edge_color_micro: [0, 1_000_000, 0, 1_000_000],
            inner_width_micro: 2_000_000,
            effect_strength_micro: 1_000_000,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut styles = vec![None; 256];
    styles[1] = Some(style);
    styles[2] = Some(style);
    rig.activate(&device, &SceneContours::new([32, 24], styles).unwrap());
    let same = rig.draw(&device, &queue, 123, [0.0; 2]);
    assert_eq!(pixel(&same, 32, 15, 12), [0, 0, 0, 255]);
    assert_eq!(pixel(&same, 32, 16, 12), [0, 0, 0, 255]);
    assert_eq!(pixel(&same, 32, 8, 12), [0, 255, 0, 255]);
    expected_pixel(pixel(&same, 32, 9, 12), [0.0, 0.5, 0.0, 1.0]);
    rig.write_ids(&device, &queue, true);
    let distinct = rig.draw(&device, &queue, 123, [0.0; 2]);
    assert_eq!(pixel(&distinct, 32, 15, 12), [0, 255, 0, 255]);
    assert_eq!(pixel(&distinct, 32, 16, 12), [0, 255, 0, 255]);
}

#[test]
fn gpu_contour_grain_and_interlacing_match_fixed_clock_pixel_oracles() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [32, 24], [32, 24], 1);
    rig.activate(
        &device,
        &table(SceneContourStyle {
            size_micro: 0,
            fill: Some(SceneContourFill {
                filler_color_micro: [1_000_000, 0, 0, 250_000],
                effect_strength_micro: 1_000_000,
                grain_strength_micro: 1_000_000,
                interlacing_strength_micro: 500_000,
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    let pixels = rig.draw(&device, &queue, 123, [0.0; 2]);
    for y in [10_u32, 11] {
        let noise = super::super::reference::grain([12, y], 123);
        let row = if y == 10 { 1.0 } else { 0.5 };
        expected_pixel(
            pixel(&pixels, 32, 12, i32::try_from(y).unwrap()),
            [0.25 * (1.0 + noise) * row, 0.0, 0.0, 1.0],
        );
    }
    assert_eq!(pixels, rig.draw(&device, &queue, 123, [0.0; 2]));
}

#[test]
fn gpu_contour_aberration_reads_nonuniform_colour_only_within_same_id() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [32, 24], [32, 24], 1);
    rig.source_pattern = true;
    rig.write_ids(&device, &queue, true);
    let style = SceneContourStyle {
        size_micro: 0,
        fill: Some(SceneContourFill {
            effect_strength_micro: 1_000_000,
            aberration_shift_micro: 2_000_000,
            aberration_strength_micro: 1_000_000,
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut styles = vec![None; 256];
    styles[1] = Some(style);
    styles[2] = Some(style);
    rig.activate(&device, &SceneContours::new([32, 24], styles).unwrap());
    let pixels = rig.draw(&device, &queue, 123, [0.0; 2]);
    for (x, red_x, blue_x) in [(12, 10, 14), (15, 13, 15), (16, 16, 18)] {
        let mut expected = pattern(x, 12);
        expected[0] = pattern(red_x, 12)[0];
        expected[2] = pattern(blue_x, 12)[2];
        expected_pixel(pixel(&pixels, 32, x, 12), expected);
    }
}

#[test]
fn gpu_contour_ineligible_nearer_seed_does_not_hide_wider_style() {
    let (device, queue) = crate::gpu_tests::gpu();
    let mut rig = Rig::new(&device, &queue, [32, 24], [32, 24], 1);
    rig.write_ids(&device, &queue, true);
    let mut styles = vec![None; 256];
    styles[1] = Some(SceneContourStyle {
        size_micro: 500_000,
        color_micro: [1_000_000, 0, 0, 1_000_000],
        ..Default::default()
    });
    styles[2] = Some(SceneContourStyle {
        size_micro: 3_000_000,
        color_micro: [0, 0, 1_000_000, 1_000_000],
        ..Default::default()
    });
    rig.activate(&device, &SceneContours::new([32, 24], styles).unwrap());
    let pixels = rig.draw(&device, &queue, 123, [0.0; 2]);
    assert_eq!(pixel(&pixels, 32, 15, 4), [0, 0, 255, 255]);
    assert_eq!(pixel(&pixels, 32, 10, 5), [0, 0, 0, 255]);
}
