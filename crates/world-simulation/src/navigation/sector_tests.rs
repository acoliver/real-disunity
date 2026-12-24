use super::*;

const SIDE: usize = 64;

fn grid(width: usize, height: usize, costs: &[u8]) -> NavGrid {
    NavGrid::new(1.0, [0, 0], width, height, costs).unwrap()
}

fn beside(at: usize, width: usize, height: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (at % width, at / width);
    [
        (x > 0, at.wrapping_sub(1)),
        (x + 1 < width, at + 1),
        (y > 0, at.wrapping_sub(width)),
        (y + 1 < height, at + width),
    ]
    .into_iter()
    .filter_map(|(inside, next)| inside.then_some(next))
}

/// Region labels from a flood over the whole grid.
fn reference(costs: &[u8], width: usize, height: usize) -> Vec<u32> {
    let mut labels = vec![0; costs.len()];
    let mut region = 0;
    for start in 0..costs.len() {
        if costs[start] == 0 || labels[start] != 0 {
            continue;
        }
        region += 1;
        labels[start] = region;
        let mut pending = vec![start];
        while let Some(at) = pending.pop() {
            for next in beside(at, width, height) {
                if costs[next] != 0 && labels[next] == 0 {
                    labels[next] = region;
                    pending.push(next);
                }
            }
        }
    }
    labels
}

fn assert_same_regions(grid: &NavGrid, costs: &[u8]) {
    let expected = reference(costs, grid.width(), grid.height());
    let actual = grid.region_labels();
    assert_eq!(actual.len(), expected.len());
    let mut forward = std::collections::BTreeMap::new();
    let mut reverse = std::collections::BTreeMap::new();
    for (index, (&want, &got)) in expected.iter().zip(&actual).enumerate() {
        assert_eq!(want == 0, got == 0, "blocked status at tile {index}");
        if want != 0 {
            assert_eq!(*forward.entry(got).or_insert(want), want, "tile {index}");
            assert_eq!(*reverse.entry(want).or_insert(got), got, "tile {index}");
        }
    }
}

#[test]
fn local_region_updates_match_whole_grid_floods() {
    let mut state = 13u64;
    let mut random = |limit: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (state >> 33) as usize % limit
    };
    for (width, height) in [(131, 129), (64, 64), (65, 1), (1, 130), (128, 193)] {
        for blocked_share in [5, 35, 70] {
            let mut costs: Vec<u8> = (0..width * height)
                .map(|_| u8::from(random(100) >= blocked_share))
                .collect();
            let mut grid = grid(width, height, &costs);
            assert_same_regions(&grid, &costs);
            for turn in 0..45 {
                let (x, y, w, h) = if turn % 2 == 0 {
                    (random(width), random(height), 1, 1)
                } else {
                    let x = random(width);
                    let y = random(height);
                    (x, y, 1 + random(width - x), 1 + random(height - y))
                };
                let replacement: Vec<u8> = (0..w * h)
                    .map(|_| u8::from(random(100) >= blocked_share))
                    .collect();
                grid.update(
                    NavRect {
                        x,
                        y,
                        width: w,
                        height: h,
                    },
                    &replacement,
                )
                .unwrap();
                for (offset, cost) in replacement.iter().copied().enumerate() {
                    costs[(y + offset / w) * width + x + offset % w] = cost;
                }
                assert_same_regions(&grid, &costs);
            }
        }
    }
}

#[test]
fn cross_sector_wall_and_corner_gaps_close_and_reopen_routes() {
    fn set(grid: &mut NavGrid, x: usize, y: usize, cost: u8) {
        let tile = NavRect {
            x,
            y,
            width: 1,
            height: 1,
        };
        grid.update(tile, &[cost]).unwrap();
    }
    fn status(grid: &NavGrid, start: [i32; 2], goal: [i32; 2]) -> SearchStatus {
        let query = NavQuery {
            start,
            goals: vec![goal],
            profile: NavProfile::default(),
            circle: None,
            partial: false,
        };
        search(grid, &query).unwrap().status
    }
    use SearchStatus::{Found, Unreachable};
    let side = SIDE * 2;
    let wall = |gap: usize| -> Vec<u8> { (0..side).map(|y| u8::from(y == gap)).collect() };
    let column = |x: usize| NavRect {
        x,
        y: 0,
        width: 1,
        height: side,
    };
    let mut world = grid(side, side, &vec![1; side * side]);
    let across = |world: &NavGrid| status(world, [0, 32], [127, 32]);
    world.update(column(63), &wall(32)).unwrap();
    assert_eq!(across(&world), Found);
    set(&mut world, 63, 32, 0);
    assert_eq!(across(&world), Unreachable);
    set(&mut world, 63, 32, 1);
    assert_eq!(across(&world), Found);
    // Gaps one tile apart on the two sides of the edge touch only at a closed corner.
    world.update(column(64), &wall(33)).unwrap();
    assert_eq!(across(&world), Unreachable);
    set(&mut world, 64, 32, 1);
    assert_eq!(across(&world), Found);

    // Only the first and the last sector are open, and they touch at one corner.
    let costs: Vec<u8> = (0..side * side)
        .map(|index| u8::from((index % side < SIDE) == (index / side < SIDE)))
        .collect();
    let mut corner = grid(side, side, &costs);
    let through = |corner: &NavGrid| status(corner, [62, 62], [65, 65]);
    assert_eq!(through(&corner), Unreachable);
    for (x, y) in [(64, 63), (63, 64)] {
        set(&mut corner, x, y, 1);
        assert_eq!(through(&corner), Found);
        set(&mut corner, x, y, 0);
        assert_eq!(through(&corner), Unreachable);
    }
}

#[test]
fn updates_without_a_query_between_them_keep_the_other_sectors_labels() {
    let mut grid = grid(SIDE * 3, SIDE, &vec![1; SIDE * SIDE * 3]);
    let before = grid.region_sector_ptrs();
    for x in [0, SIDE * 2] {
        let tile = NavRect {
            x,
            y: 0,
            width: 1,
            height: 1,
        };
        grid.update(tile, &[0]).unwrap();
    }
    let after = grid.region_sector_ptrs();
    let kept: Vec<bool> = before
        .iter()
        .zip(&after)
        .map(|(old, new)| std::sync::Arc::ptr_eq(old, new))
        .collect();
    assert_eq!(kept, [false, true, false]);
}

#[test]
fn clones_share_labels_built_later_and_keep_their_own_after_a_block() {
    let mut changed = grid(130, 70, &vec![1; 130 * 70]);
    let shared = changed.clone();
    let snapshot = changed.clone();
    let built = changed.region_sector_ptrs();
    assert!(std::sync::Arc::ptr_eq(
        &built[0],
        &shared.region_sector_ptrs()[0]
    ));
    let mut unbuilt = grid(130, 70, &vec![1; 130 * 70]);
    let unbuilt_snapshot = unbuilt.clone();
    let column = NavRect {
        x: 64,
        y: 0,
        width: 1,
        height: 70,
    };
    for world in [&mut changed, &mut unbuilt] {
        world.update(column, &[0; 70]).unwrap();
        assert_same_regions(world, &grid_costs(world));
    }
    for world in [&snapshot, &unbuilt_snapshot] {
        assert_same_regions(world, &vec![1; 130 * 70]);
    }
}

#[test]
fn changed_sectors_are_relabelled_and_untouched_sector_labels_are_shared() {
    let costs = vec![1; 192 * 128];
    let mut grid = grid(192, 128, &costs);
    grid.region_labels();
    let before = grid.region_sector_ptrs();
    grid.update(
        NavRect {
            x: 1,
            y: 1,
            width: 1,
            height: 1,
        },
        &[0],
    )
    .unwrap();
    grid.region_labels();
    let after = grid.region_sector_ptrs();
    assert!(!std::sync::Arc::ptr_eq(&before[0], &after[0]));
    assert!(std::sync::Arc::ptr_eq(&before[1], &after[1]));
    assert!(std::sync::Arc::ptr_eq(&before[2], &after[2]));
    assert!(std::sync::Arc::ptr_eq(&before[3], &after[3]));
    assert!(std::sync::Arc::ptr_eq(&before[4], &after[4]));
    assert!(std::sync::Arc::ptr_eq(&before[5], &after[5]));
}

#[test]
fn multiple_updates_snapshots_and_open_cost_changes_preserve_region_semantics() {
    let mut built = grid(130, 70, &vec![1; 130 * 70]);
    built.region_labels();
    let built_snapshot = built.clone();
    built
        .update(
            NavRect {
                x: 64,
                y: 0,
                width: 1,
                height: 70,
            },
            &[0; 70],
        )
        .unwrap();
    built
        .update(
            NavRect {
                x: 65,
                y: 0,
                width: 1,
                height: 70,
            },
            &[0; 70],
        )
        .unwrap();
    assert_same_regions(&built, &grid_costs(&built));
    assert_same_regions(&built_snapshot, &vec![1; 130 * 70]);

    let mut unbuilt = grid(130, 70, &vec![1; 130 * 70]);
    let unbuilt_snapshot = unbuilt.clone();
    let storage = unbuilt.region_storage_ptr();
    unbuilt
        .update(
            NavRect {
                x: 1,
                y: 1,
                width: 1,
                height: 1,
            },
            &[9],
        )
        .unwrap();
    assert!(std::sync::Arc::ptr_eq(
        &storage,
        &unbuilt.region_storage_ptr()
    ));
    assert_same_regions(&unbuilt_snapshot, &vec![1; 130 * 70]);
    assert_same_regions(&unbuilt, &vec![1; 130 * 70]);
}

fn grid_costs(grid: &NavGrid) -> Vec<u8> {
    (0..grid.width() * grid.height())
        .map(|index| grid.cost(grid.position(index)).unwrap())
        .collect()
}
