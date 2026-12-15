use super::contour::reference::*;
use worldrunner_render_plan::{SceneContourBlend, SceneContourFill, SceneContourStyle};

fn exact(actual: f64, expected: f64) {
    assert_eq!(actual.to_bits(), expected.to_bits());
}
fn exact_channels<const N: usize>(actual: [f64; N], expected: [f64; N]) {
    assert_eq!(actual.map(f64::to_bits), expected.map(f64::to_bits));
}

#[test]
fn contour_pulse_endpoints_and_radius_scaling() {
    exact(pulse(0, 1000, 2.0), 0.0);
    exact(pulse(500, 1000, 2.0), 1.0);
    exact(pulse(1000, 1000, 2.0), 0.0);
    exact(pulse(123, 0, 0.0), 1.0);
    exact(radius(4_000_000, 540, 1080), 2.0);
}

#[test]
fn contour_majority_counts_zero_and_breaks_ties_by_lower_id() {
    assert_eq!(majority(&[2, 2, 1, 1]), 1);
    assert_eq!(majority(&[255, 255, 0, 0]), 0);
    assert_eq!(majority(&[0, 1, 1, 1]), 1);
}

#[test]
fn contour_radius_eligibility_precedes_distance_id_and_seed_ties() {
    let candidates = [
        Seed {
            id: 1,
            pixel: [1, 0],
            radius: 0.5,
        },
        Seed {
            id: 4,
            pixel: [0, 2],
            radius: 3.0,
        },
        Seed {
            id: 2,
            pixel: [2, 0],
            radius: 3.0,
        },
        Seed {
            id: 2,
            pixel: [-2, 0],
            radius: 3.0,
        },
    ];
    assert_eq!(winner([0, 0], &candidates), Some(candidates[3]));
    exact(coverage(2.0, 2.0), 0.5);
    exact(coverage(1.0, 2.0), 1.0);
    exact(coverage(1.5, 2.0), 1.0);
    exact(coverage(1.0, 1.0), 0.5);
}

#[test]
fn contour_zero_strengths_are_exact_identities_and_alpha_is_preserved() {
    let color = [0.13, 0.27, 0.61, 0.4];
    for blend in [SceneContourBlend::AlphaOver, SceneContourBlend::Additive] {
        exact_channels(overlay(color, [1.0; 4], 0.0, blend), color);
    }
    let style = SceneContourStyle {
        fill: Some(SceneContourFill {
            filler_color_micro: [1_000_000; 4],
            ..Default::default()
        }),
        ..Default::default()
    };
    exact_channels(fill(color, color, 1.0, 1.0, style.fill.unwrap()), color);
    exact(
        overlay(color, [1.0; 4], 1.0, SceneContourBlend::AlphaOver)[3],
        color[3],
    );
    for clock in [0, 1, 1234] {
        assert!((-1.0..=1.0).contains(&grain([3, 4], clock)));
    }
}

#[test]
fn contour_explicit_nearest_mapping_uses_render_scale_and_jitter() {
    exact_channels(
        map_id([5.5, 7.5], [16, 12], [32, 24], [0.25, -0.25]),
        [3.0, 3.0],
    );
    exact_channels(map_id([5.5, 7.5], [32, 24], [32, 24], [0.0; 2]), [5.0, 7.0]);
}

#[test]
fn contour_fill_components_obey_same_id_and_zero_modulation_rules() {
    let center = [0.1, 0.2, 0.3, 0.4];
    exact_channels(aberrated(center, [[1.0; 4], [0.0; 4]], [2, 2], 1), center);
    exact_channels(
        aberrated(center, [[1.0; 4], [0.0; 4]], [1, 2], 1),
        [1.0, 0.2, 0.3, 0.4],
    );
    exact(modulation(-1.0, 0.0, 1, 0.0), 1.0);
    exact(modulation(1.0, 1.0, 0, 1.0), 2.0);
    exact(modulation(1.0, 1.0, 1, 1.0), 0.0);
    let fill_style = SceneContourFill {
        filler_color_micro: [1_000_000, 0, 0, 1_000_000],
        edge_color_micro: [0, 1_000_000, 0, 1_000_000],
        effect_strength_micro: 1_000_000,
        ..Default::default()
    };
    exact_channels(
        fill(center, [1.0; 4], 0.0, 1.0, fill_style),
        [1.0, 0.0, 0.0, 0.4],
    );
    exact_channels(
        fill(center, [1.0; 4], 1.0, 1.0, fill_style),
        [0.0, 1.0, 0.0, 0.4],
    );
    exact_channels(fill(center, [1.0; 4], 1.0, 0.0, fill_style), center);
}

#[test]
fn contour_nonuniform_fixture_shader_is_valid() {
    let module =
        naga::front::wgsl::parse_str(include_str!("contour/gpu_tests/pattern.wgsl")).unwrap();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap();
}
