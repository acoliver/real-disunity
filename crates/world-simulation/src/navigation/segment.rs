/// Visits the tiles that a straight segment between two tile centers crosses, from the first to the last, and stops at
/// the first tile that `accept` refuses. Where the segment passes exactly through a tile corner, both tiles beside the
/// corner are visited too. Returns whether every visited tile was accepted.
pub(super) fn segment_accepts(
    from: [i32; 2],
    to: [i32; 2],
    mut accept: impl FnMut([i32; 2]) -> bool,
) -> bool {
    let run = u128::from(from[0].abs_diff(to[0]));
    let rise = u128::from(from[1].abs_diff(to[1]));
    let step = [0, 1].map(|axis| 2 * i32::from(to[axis] > from[axis]) - 1);
    let (mut across, mut along) = (0u128, 0u128);
    let mut tile = from;
    if !accept(tile) {
        return false;
    }
    while across < run || along < rise {
        // The next vertical and horizontal tile edges, compared as fractions of the segment.
        let vertical = (2 * across + 1) * rise;
        let horizontal = (2 * along + 1) * run;
        if vertical == horizontal
            && !(accept([tile[0] + step[0], tile[1]]) && accept([tile[0], tile[1] + step[1]]))
        {
            return false;
        }
        if vertical <= horizontal {
            tile[0] += step[0];
            across += 1;
        }
        if horizontal <= vertical {
            tile[1] += step[1];
            along += 1;
        }
        if !accept(tile) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visited(from: [i32; 2], to: [i32; 2]) -> Vec<[i32; 2]> {
        let mut tiles = Vec::new();
        assert!(segment_accepts(from, to, |tile| {
            tiles.push(tile);
            true
        }));
        tiles
    }

    /// Whether the segment touches the closed square of a tile, in doubled coordinates.
    fn touches(from: [i32; 2], to: [i32; 2], tile: [i32; 2]) -> bool {
        let overlaps = (0..2).all(|axis| {
            let (low, high) = (from[axis].min(to[axis]), from[axis].max(to[axis]));
            2 * low <= 2 * tile[axis] + 1 && 2 * high >= 2 * tile[axis] - 1
        });
        let sides = [[-1, -1], [-1, 1], [1, -1], [1, 1]].map(|corner: [i32; 2]| {
            (to[0] - from[0]) * (2 * tile[1] + corner[1] - 2 * from[1])
                - (to[1] - from[1]) * (2 * tile[0] + corner[0] - 2 * from[0])
        });
        overlaps && sides.iter().any(|side| *side >= 0) && sides.iter().any(|side| *side <= 0)
    }

    #[test]
    fn a_segment_visits_exactly_the_tiles_it_touches_once_each() {
        let from = [2, -3];
        for x in -7..=11 {
            for y in -12..=6 {
                let to = [x, y];
                let mut tiles = visited(from, to);
                assert_eq!(tiles.first(), Some(&from));
                assert_eq!(tiles.last(), Some(&to));
                let mut expected = Vec::new();
                for tile_x in -9..=13 {
                    for tile_y in -14..=8 {
                        if touches(from, to, [tile_x, tile_y]) {
                            expected.push([tile_x, tile_y]);
                        }
                    }
                }
                tiles.sort_unstable();
                assert_eq!(tiles, expected, "{from:?} to {to:?}");
            }
        }
    }

    #[test]
    fn a_segment_stops_at_the_first_refused_tile() {
        let mut seen = Vec::new();
        assert!(!segment_accepts([0, 0], [5, 0], |tile| {
            seen.push(tile);
            tile != [2, 0]
        }));
        assert_eq!(seen, [[0, 0], [1, 0], [2, 0]]);
    }

    #[test]
    fn a_segment_across_the_whole_coordinate_range_does_not_overflow() {
        let mut count = 0;
        assert!(!segment_accepts(
            [i32::MIN, i32::MAX],
            [i32::MAX, i32::MIN],
            |_| {
                count += 1;
                count < 1000
            }
        ));
        assert_eq!(count, 1000);
    }
}

/// How many path points ahead shortening looks for a clear straight segment. It bounds the work on long paths.
const SHORTEN_LOOKAHEAD: usize = 64;

/// Returns the indices of the path points to keep. `link_ends` holds the index of the point each link leads to, in
/// ascending order. `cost` gives a tile's area cost, or `None` where a path may not go.
pub(super) fn shortened(
    points: &[[i32; 2]],
    link_ends: &[usize],
    cost: impl Fn([i32; 2]) -> Option<u32>,
) -> Vec<usize> {
    let mut kept = vec![0];
    let mut anchor = 0;
    while anchor + 1 < points.len() {
        // A segment may end at the point where a link starts, but not beyond it.
        let limit = link_ends
            .iter()
            .find(|end| **end > anchor)
            .map_or(points.len() - 1, |end| end - 1)
            .min(anchor + SHORTEN_LOOKAHEAD);
        let next = (anchor + 2..=limit)
            .rev()
            .find(|&end| {
                let dearest = points[anchor..=end]
                    .iter()
                    .filter_map(|point| cost(*point))
                    .max();
                segment_accepts(points[anchor], points[end], |tile| {
                    // The search may start on a blocked tile.
                    tile == points[0] || cost(tile).is_some_and(|cost| Some(cost) <= dearest)
                })
            })
            .unwrap_or(anchor + 1);
        kept.push(next);
        anchor = next;
    }
    kept
}

#[cfg(test)]
mod shorten_tests {
    use super::*;

    fn map(rows: &'static [&'static str]) -> impl Fn([i32; 2]) -> Option<u32> {
        move |[x, y]| {
            let row = rows.get(usize::try_from(y).ok()?)?;
            let tile = row.as_bytes().get(usize::try_from(x).ok()?)?;
            (*tile != b'#').then(|| u32::from(*tile - b'0'))
        }
    }

    #[test]
    fn an_open_path_keeps_only_its_ends() {
        let path = [[0, 0], [1, 1], [2, 1], [3, 1], [4, 1]];
        assert_eq!(shortened(&path, &[], map(&["11111", "11111"])), [0, 4]);
        assert_eq!(shortened(&path[..1], &[], map(&["11111"])), [0]);
    }

    #[test]
    fn a_corner_beside_a_blocked_tile_is_kept() {
        let path = [[0, 0], [0, 1], [0, 2], [1, 2], [2, 2]];
        assert_eq!(
            shortened(&path, &[], map(&["111", "1#1", "111"])),
            [0, 2, 4]
        );
    }

    #[test]
    fn a_segment_enters_no_tile_dearer_than_the_stretch_it_replaces() {
        let path = [[0, 0], [0, 1], [0, 2], [1, 2], [2, 2]];
        assert_eq!(
            shortened(&path, &[], map(&["111", "151", "111"])),
            [0, 2, 4]
        );
        assert_eq!(shortened(&path, &[], map(&["111", "151", "115"])), [0, 4]);
    }

    #[test]
    fn both_ends_of_a_link_are_kept() {
        let path = [[0, 0], [1, 0], [2, 0], [5, 0], [6, 0], [7, 0]];
        assert_eq!(shortened(&path, &[3], map(&["11111111"])), [0, 2, 3, 5]);
        let chain = [[0, 0], [3, 0], [6, 0], [7, 0]];
        assert_eq!(shortened(&chain, &[1, 2], map(&["11111111"])), [0, 1, 2, 3]);
    }

    #[test]
    fn a_path_may_leave_a_blocked_start_but_not_enter_another_blocked_tile() {
        let path = [[0, 0], [1, 0], [2, 0]];
        assert_eq!(shortened(&path, &[], map(&["#11"])), [0, 2]);
        assert_eq!(shortened(&path, &[], map(&["##1"])), [0, 1, 2]);
    }

    #[test]
    fn a_long_path_is_shortened_in_bounded_stretches() {
        let path: Vec<[i32; 2]> = (0..150).map(|x| [x, 0]).collect();
        assert_eq!(shortened(&path, &[], |_| Some(1)), [0, 64, 128, 149]);
    }
}
