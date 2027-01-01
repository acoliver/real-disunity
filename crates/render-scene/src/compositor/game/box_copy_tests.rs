//! The box mean rule and the extent it resolves to, on synthetic texels.
use super::{box_mean, output_extent, replicated_grid};
use crate::compositor::game::TargetExtent;

/// Asserts two grids agree exactly, channel by channel, on values the rule produces exactly.
fn assert_grid(actual: &[[f32; 4]], expected: &[[f32; 4]]) {
    assert_eq!(actual.len(), expected.len());
    for (index, (found, wanted)) in actual.iter().zip(expected.iter()).enumerate() {
        for channel in 0..4 {
            assert!(
                (found[channel] - wanted[channel]).abs() < 1e-6,
                "texel {index} channel {channel}: {found:?} against {wanted:?}"
            );
        }
    }
}

#[test]
fn half_frame_extent_rounds_up_per_axis() {
    assert_eq!(output_extent(TargetExtent::HalfFrame, [6, 4]), Some([3, 2]));
    assert_eq!(output_extent(TargetExtent::HalfFrame, [5, 3]), Some([3, 2]));
    assert_eq!(output_extent(TargetExtent::HalfFrame, [1, 1]), Some([1, 1]));
    assert_eq!(output_extent(TargetExtent::Frame, [5, 3]), Some([5, 3]));
    assert_eq!(output_extent(TargetExtent::Fixed([4, 4]), [5, 3]), None);
}

#[test]
fn box_mean_sums_in_order_with_edge_clamp_and_writes_alpha_one() {
    // 4x2 source: distinct RGB and varying alpha. The two half pixels are the means of the
    // two 2x2 blocks, alpha 1 regardless of the source alpha.
    let source: Vec<[f32; 4]> = (0..8i16)
        .map(|i| {
            let f = f32::from(i);
            [f, f + 0.5, f * 2.0, 0.25 * f]
        })
        .collect();
    assert_grid(
        &box_mean(&source, [4, 2], [2, 1]),
        &[[2.5, 3.0, 5.0, 1.0], [4.5, 5.0, 9.0, 1.0]],
    );
    // A 3x1 source repeats the last column for the right edge block.
    let row = vec![
        [1.0, 0.0, 0.0, 0.0],
        [2.0, 0.0, 0.0, 0.0],
        [4.0, 0.0, 0.0, 0.0],
    ];
    assert_grid(
        &box_mean(&row, [3, 1], [2, 1]),
        &[[1.5, 0.0, 0.0, 1.0], [4.0, 0.0, 0.0, 1.0]],
    );
    assert_grid(
        &box_mean(&[[2.0, 4.0, 6.0, 0.25]], [1, 1], [1, 1]),
        &[[2.0, 4.0, 6.0, 1.0]],
    );
}

#[test]
fn replicated_grid_repeats_each_block_mean_across_the_frame() {
    // A row with block means 0 and 1 at width 4.
    let source = vec![
        [0.0, 0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
    ];
    let grid = replicated_grid(&source, [4, 1]);
    assert_grid(
        &grid,
        &[
            [0.0, 0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
        ],
    );
}
