//! Byte checks for the asymmetric fixture, after separate dispatch and copy/map identity checks.

const MAP_PITCH: usize = 256;
const MAP_EDGE: usize = 8;
const DISPLAY_EDGE: usize = 16;
type Pixel = [u8; 4];

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    AtlasLength(usize),
    AtlasTexel([usize; 2]),
    PreLength(usize),
    DisplayLength(usize),
    DisplayTexel([usize; 2]),
}

#[derive(Clone, Copy)]
pub enum Region {
    A,
    B,
}

const POISON: Pixel = [13, 37, 73, 255];
const A_TOP: [usize; 2] = [1, 5];
const B_TOP: [usize; 2] = [5, 2];
const A_PIXELS: [Pixel; 4] = [
    [255, 0, 0, 255],
    [0, 255, 0, 255],
    [0, 0, 255, 255],
    [255, 255, 0, 255],
];
const B_PIXELS: [Pixel; 4] = [
    [0, 255, 255, 255],
    [255, 0, 255, 255],
    [255, 255, 255, 255],
    [128, 64, 32, 255],
];

fn in_patch([x, y]: [usize; 2], [left, top]: [usize; 2]) -> Option<usize> {
    let (dx, dy) = (x.checked_sub(left)?, y.checked_sub(top)?);
    (dx < 2 && dy < 2).then_some(dy * 2 + dx)
}

fn pixel(bytes: &[u8], pitch: usize, [x, y]: [usize; 2]) -> Pixel {
    let offset = y * pitch + x * 4;
    bytes[offset..offset + 4].try_into().expect("RGBA8 texel")
}

fn check_atlas(raw_atlas: &[u8]) -> Result<(), Error> {
    if raw_atlas.len() != MAP_PITCH * MAP_EDGE {
        return Err(Error::AtlasLength(raw_atlas.len()));
    }
    for y in 0..MAP_EDGE {
        for x in 0..MAP_EDGE {
            let xy = [x, y];
            let expected = if let Some(i) = in_patch(xy, A_TOP) {
                A_PIXELS[i]
            } else if let Some(i) = in_patch(xy, B_TOP) {
                B_PIXELS[i]
            } else {
                POISON
            };
            if pixel(raw_atlas, MAP_PITCH, xy) != expected {
                return Err(Error::AtlasTexel(xy));
            }
        }
    }
    Ok(())
}

fn check_lengths_and_atlas(raw_atlas: &[u8], display_rgba: &[u8]) -> Result<(), Error> {
    check_atlas(raw_atlas)?;
    if display_rgba.len() != DISPLAY_EDGE * DISPLAY_EDGE * 4 {
        return Err(Error::DisplayLength(display_rgba.len()));
    }
    Ok(())
}

pub fn check_asymmetric_pair(
    raw_atlas: &[u8],
    display_rgba: &[u8],
    region: Region,
) -> Result<(), Error> {
    check_lengths_and_atlas(raw_atlas, display_rgba)?;
    let [left, top] = match region {
        Region::A => A_TOP,
        Region::B => B_TOP,
    };
    // The upper edge of a layer quad samples the larger atlas V.
    for dy in 0..2 {
        for dx in 0..2 {
            let display_xy = [4 + dx, 9 + dy];
            if pixel(display_rgba, DISPLAY_EDGE * 4, display_xy)
                != pixel(raw_atlas, MAP_PITCH, [left + dx, top + 1 - dy])
            {
                return Err(Error::DisplayTexel(display_xy));
            }
        }
    }
    Ok(())
}

/// Two interior taps in the bottom-first `[4,5,4,4]` stretch of A distinguish point from
/// linear filtering. The dispatch witness must establish geometry, coverage and bindings.
pub fn check_fractional_a_point(raw_atlas: &[u8], display_rgba: &[u8]) -> Result<(), Error> {
    check_lengths_and_atlas(raw_atlas, display_rgba)?;
    let [left, row] = A_TOP;
    for (display_xy, atlas_xy) in [([5, 8], [left, row + 1]), ([6, 9], [left + 1, row])] {
        if pixel(display_rgba, DISPLAY_EDGE * 4, display_xy)
            != pixel(raw_atlas, MAP_PITCH, atlas_xy)
        {
            return Err(Error::DisplayTexel(display_xy));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atlas() -> Vec<u8> {
        let mut raw = vec![0xbd; MAP_PITCH * MAP_EDGE];
        for y in 0..MAP_EDGE {
            for x in 0..MAP_EDGE {
                put(&mut raw, MAP_PITCH, [x, y], [13, 37, 73, 255]);
            }
        }
        for (xy, p) in [
            ([1, 5], [255, 0, 0, 255]),
            ([2, 5], [0, 255, 0, 255]),
            ([1, 6], [0, 0, 255, 255]),
            ([2, 6], [255, 255, 0, 255]),
            ([5, 2], [0, 255, 255, 255]),
            ([6, 2], [255, 0, 255, 255]),
            ([5, 3], [255, 255, 255, 255]),
            ([6, 3], [128, 64, 32, 255]),
        ] {
            put(&mut raw, MAP_PITCH, xy, p);
        }
        raw
    }

    fn put(bytes: &mut [u8], pitch: usize, [x, y]: [usize; 2], p: Pixel) {
        let start = y * pitch + 4 * x;
        bytes[start..start + 4].copy_from_slice(&p);
    }

    fn display(taps: [Pixel; 4]) -> Vec<u8> {
        let mut rgba = vec![0x93; DISPLAY_EDGE * DISPLAY_EDGE * 4];
        for (xy, p) in [[4, 9], [5, 9], [4, 10], [5, 10]].into_iter().zip(taps) {
            put(&mut rgba, DISPLAY_EDGE * 4, xy, p);
        }
        rgba
    }

    // The stock layer quad maps its upper edge to the larger raw atlas row.
    const A: [Pixel; 4] = [
        [0, 0, 255, 255],
        [255, 255, 0, 255],
        [255, 0, 0, 255],
        [0, 255, 0, 255],
    ];
    const B: [Pixel; 4] = [
        [255, 255, 255, 255],
        [128, 64, 32, 255],
        [0, 255, 255, 255],
        [255, 0, 255, 255],
    ];

    #[test]
    fn unfolds_both_patterns_without_treating_padding_as_texels() {
        let raw = atlas();
        assert_eq!(check_asymmetric_pair(&raw, &display(A), Region::A), Ok(()));
        assert_eq!(check_asymmetric_pair(&raw, &display(B), Region::B), Ok(()));
    }

    #[test]
    fn rejects_display_rows_in_raw_atlas_order() {
        let raw_order = display([A[2], A[3], A[0], A[1]]);
        assert_eq!(
            check_asymmetric_pair(&atlas(), &raw_order, Region::A),
            Err(Error::DisplayTexel([4, 9]))
        );
    }

    #[test]
    fn rejects_flipped_physical_atlas_rows() {
        let raw: Vec<_> = atlas()
            .chunks_exact(MAP_PITCH)
            .rev()
            .flatten()
            .copied()
            .collect();
        assert_eq!(
            check_asymmetric_pair(&raw, &display(A), Region::A),
            Err(Error::AtlasTexel([1, 1]))
        );
    }

    #[test]
    fn rejects_a_bad_texel_in_the_unused_region() {
        let mut raw = atlas();
        put(&mut raw, MAP_PITCH, [6, 3], [128, 64, 32, 254]);
        assert_eq!(
            check_asymmetric_pair(&raw, &display(A), Region::A),
            Err(Error::AtlasTexel([6, 3]))
        );
    }

    #[test]
    fn rejects_altered_poison_outside_both_regions() {
        let mut raw = atlas();
        put(&mut raw, MAP_PITCH, [7, 7], [255, 0, 0, 255]);
        assert_eq!(
            check_asymmetric_pair(&raw, &display(A), Region::A),
            Err(Error::AtlasTexel([7, 7]))
        );
    }

    #[test]
    fn rejects_tight_partial_and_extra_atlas_rows() {
        let raw = atlas();
        let tight: Vec<_> = raw
            .chunks_exact(MAP_PITCH)
            .flat_map(|row| row[..32].iter().copied())
            .collect();
        let mut over = raw.clone();
        over.push(0);
        for candidate in [tight.as_slice(), &raw[..1824], &over] {
            assert_eq!(
                check_asymmetric_pair(candidate, &display(A), Region::A),
                Err(Error::AtlasLength(candidate.len()))
            );
        }
    }

    #[test]
    fn rejects_wrong_uv_with_both_atlas_regions_intact() {
        assert_eq!(
            check_asymmetric_pair(&atlas(), &display(B), Region::A),
            Err(Error::DisplayTexel([4, 9]))
        );
    }

    #[test]
    fn rejects_one_wrong_display_texel_after_three_matching_taps() {
        let mut taps = A;
        taps[3] = B[3];
        assert_eq!(
            check_asymmetric_pair(&atlas(), &display(taps), Region::A),
            Err(Error::DisplayTexel([5, 10]))
        );
    }

    fn fractional_display(taps: [Pixel; 2]) -> Vec<u8> {
        let mut display = vec![0x93; DISPLAY_EDGE * DISPLAY_EDGE * 4];
        for (xy, rgba) in [[5, 8], [6, 9]].into_iter().zip(taps) {
            put(&mut display, DISPLAY_EDGE * 4, xy, rgba);
        }
        display
    }

    #[test]
    fn fractional_point_accepts_distinct_interior_texels() {
        let display = fractional_display([A[0], A[3]]);
        assert_eq!(check_fractional_a_point(&atlas(), &display), Ok(()));
    }

    #[test]
    fn fractional_point_rejects_srgb_encoded_linear_filtering() {
        let display = fractional_display([[165, 137, 198, 255], [165, 225, 71, 255]]);
        assert_eq!(
            check_fractional_a_point(&atlas(), &display),
            Err(Error::DisplayTexel([5, 8]))
        );
    }

    #[test]
    fn fractional_point_rejects_wrong_second_tap_with_correct_first_tap() {
        let display = fractional_display([A[0], [0, 255, 0, 254]]);
        assert_eq!(
            check_fractional_a_point(&atlas(), &display),
            Err(Error::DisplayTexel([6, 9]))
        );
    }

    #[test]
    fn fractional_point_checks_atlas_padding_and_exact_display_length() {
        let raw = atlas();
        let mut display = fractional_display([A[0], A[3]]);
        assert_eq!(
            check_fractional_a_point(&raw[..1824], &display),
            Err(Error::AtlasLength(1824))
        );
        display.push(0);
        assert_eq!(
            check_fractional_a_point(&raw, &display),
            Err(Error::DisplayLength(1025))
        );
    }

    #[test]
    fn rejects_tailed_display_even_if_all_four_taps_match() {
        let mut tail = display(B);
        tail.push(0);
        assert_eq!(
            check_asymmetric_pair(&atlas(), &tail, Region::B),
            Err(Error::DisplayLength(tail.len()))
        );
    }

    fn normalized_pre() -> Vec<u8> {
        (0..=255u8).flat_map(|i| [i, 19, 37, 255]).collect()
    }

    fn composite(pre: &[u8], projection: Projection) -> Vec<u8> {
        let (taps, top, scale) = match projection {
            Projection::ExactA => (A, 9, 1),
            Projection::ExactB => (B, 9, 1),
            Projection::StretchedAPoint => (A, 7, 2),
        };
        let mut result = pre.to_vec();
        for (i, texel) in taps.into_iter().enumerate() {
            for y in 0..scale {
                for x in 0..scale {
                    put(
                        &mut result,
                        64,
                        [4 + i % 2 * scale + x, top + i / 2 * scale + y],
                        texel,
                    );
                }
            }
        }
        result
    }

    #[test]
    fn full_accepts_both_exact_regions_and_stretched_point_over_independent_pre() {
        let pre = normalized_pre();
        for projection in [
            Projection::ExactA,
            Projection::ExactB,
            Projection::StretchedAPoint,
        ] {
            assert_eq!(
                check_full_projection(&atlas(), &pre, &composite(&pre, projection), projection),
                Ok(())
            );
        }
    }

    #[test]
    fn full_rejects_missing_stretched_corner_even_when_both_taps_match() {
        let pre = normalized_pre();
        let p = Projection::StretchedAPoint;
        let mut final_rgba = composite(&pre, p);
        put(&mut final_rgba, 64, [7, 10], pixel(&pre, 64, [7, 10]));
        assert_eq!(
            check_full_projection(&atlas(), &pre, &final_rgba, p),
            Err(Error::DisplayTexel([7, 10]))
        );
    }

    #[test]
    fn full_rejects_exterior_changes_even_when_all_footprint_texels_match() {
        let pre = normalized_pre();
        for (p, xy) in [
            (Projection::StretchedAPoint, [8, 10]),
            (Projection::ExactA, [6, 10]),
            (Projection::ExactB, [15, 15]),
        ] {
            let mut final_rgba = composite(&pre, p);
            let [r, g, b, _] = pixel(&final_rgba, 64, xy);
            put(&mut final_rgba, 64, xy, [r, g, b, 254]);
            assert_eq!(
                check_full_projection(&atlas(), &pre, &final_rgba, p),
                Err(Error::DisplayTexel(xy))
            );
        }
    }

    #[test]
    fn full_rejects_short_and_excess_independent_pre() {
        let mut pre = normalized_pre();
        let p = Projection::ExactA;
        let final_rgba = composite(&pre, p);
        pre.push(0);
        for invalid in [&pre[..1023], &pre[..]] {
            assert_eq!(
                check_full_projection(&atlas(), invalid, &final_rgba, p),
                Err(Error::PreLength(invalid.len()))
            );
        }
    }

    #[test]
    fn full_rejects_crop_and_alpha_after_sampled_taps() {
        let pre = normalized_pre();
        let p = Projection::StretchedAPoint;
        for texel in [[0, 255, 0, 254], POISON, A[0]] {
            let mut final_rgba = composite(&pre, p);
            put(&mut final_rgba, 64, [7, 10], texel);
            assert_eq!(
                check_full_projection(&atlas(), &pre, &final_rgba, p),
                Err(Error::DisplayTexel([7, 10]))
            );
        }
    }

    #[test]
    fn full_rejects_bad_atlas_and_terminal_shape() {
        let pre = normalized_pre();
        let p = Projection::ExactB;
        let final_rgba = composite(&pre, p);
        let mut raw = atlas();
        put(&mut raw, MAP_PITCH, [7, 7], A[0]);
        assert_eq!(
            check_full_projection(&raw, &pre, &final_rgba, p),
            Err(Error::AtlasTexel([7, 7]))
        );
        assert_eq!(
            check_full_projection(&atlas()[..1824], &pre, &final_rgba, p),
            Err(Error::AtlasLength(1824))
        );
        assert_eq!(
            check_full_projection(&atlas(), &pre, &final_rgba[..1023], p),
            Err(Error::DisplayLength(1023))
        );
    }
}

#[derive(Clone, Copy)]
pub enum Projection {
    ExactA,
    ExactB,
    StretchedAPoint,
}

/// Checks all normalized display texels against the independent PRE and the opaque projection.
/// The caller must separately establish the copies, sampled view, sampler and admitted draw.
pub fn check_full_projection(
    atlas: &[u8],
    pre: &[u8],
    display: &[u8],
    projection: Projection,
) -> Result<(), Error> {
    const STRIDE: usize = DISPLAY_EDGE * 4;
    check_lengths_and_atlas(atlas, display)?;
    if pre.len() != display.len() {
        return Err(Error::PreLength(pre.len()));
    }
    let ([left, row], top, scale) = match projection {
        Projection::ExactA => (A_TOP, 9, 1),
        Projection::ExactB => (B_TOP, 9, 1),
        Projection::StretchedAPoint => (A_TOP, 7, 2),
    };
    for y in 0..DISPLAY_EDGE {
        for x in 0..DISPLAY_EDGE {
            let xy = [x, y];
            let expected = if (4..4 + 2 * scale).contains(&x) && (top..top + 2 * scale).contains(&y)
            {
                // Top-first display rows sample the atlas from its larger V edge.
                pixel(
                    atlas,
                    MAP_PITCH,
                    [left + (x - 4) / scale, row + 1 - (y - top) / scale],
                )
            } else {
                pixel(pre, STRIDE, xy)
            };
            if pixel(display, STRIDE, xy) != expected {
                return Err(Error::DisplayTexel(xy));
            }
        }
    }
    Ok(())
}
