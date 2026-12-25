use super::tests::reference_cost;
use super::*;

fn grid(width: usize, height: usize, costs: &[u8]) -> NavGrid {
    NavGrid::new(1.0, [0, 0], width, height, costs).unwrap()
}

fn query(start: [i32; 2], goal: [i32; 2]) -> NavQuery {
    NavQuery {
        start,
        goals: vec![goal],
        profile: NavProfile::default(),
        circle: None,
        partial: false,
    }
}

fn link(from: [i32; 2], to: [i32; 2], kind: u8, owner: u64) -> NavLink {
    NavLink {
        from,
        to,
        cost: 500,
        kind,
        owner,
        blocked_ends: false,
    }
}

fn row(costs: &[u8]) -> NavGrid {
    grid(costs.len(), 1, costs)
}

fn assert_refused(grid: &NavGrid, query: &NavQuery) {
    let result = search(grid, query).unwrap();
    assert_eq!(result.status, SearchStatus::Unreachable);
    assert_eq!(result.expanded_nodes, 0, "refused without a search");
}

fn found_cost(grid: &NavGrid, query: &NavQuery) -> u64 {
    let result = search(grid, query).unwrap();
    assert_eq!(result.status, SearchStatus::Found);
    result.path.unwrap().cost
}

#[test]
fn a_link_chain_opens_closed_regions_only_forward_and_only_when_allowed() {
    let mut grid = grid(7, 1, &[1, 0, 1, 0, 1, 0, 1]);
    let forward = query([0, 0], [6, 0]);
    assert_refused(&grid, &forward);
    grid.add_link(link([0, 0], [2, 0], 0, 1)).unwrap();
    grid.add_link(link([2, 0], [4, 0], 1, 2)).unwrap();
    grid.add_link(link([4, 0], [6, 0], 0, 3)).unwrap();
    let snapshot = grid.clone();
    assert_eq!(found_cost(&grid, &forward), 1500);
    assert_refused(&grid, &query([6, 0], [0, 0]));
    let mut masked = forward.clone();
    masked.profile.link_mask = 1;
    assert_refused(&grid, &masked);
    grid.remove_owner(2);
    assert_refused(&grid, &forward);
    assert_eq!(found_cost(&snapshot, &forward), 1500);
}

#[test]
fn tile_updates_open_and_close_regions_after_a_refusal() {
    let mut grid = grid(3, 3, &[1, 0, 1, 1, 0, 1, 1, 0, 1]);
    let across = query([0, 0], [2, 2]);
    assert_refused(&grid, &across);
    let gap = NavRect {
        x: 1,
        y: 1,
        width: 1,
        height: 1,
    };
    let closed = grid.clone();
    grid.update(gap, &[1]).unwrap();
    assert_eq!(found_cost(&grid, &across), 4000);
    assert_refused(&closed, &across);
    grid.update(gap, &[0]).unwrap();
    assert_refused(&grid, &across);
}

#[test]
fn a_blocked_start_uses_the_regions_on_both_of_its_sides() {
    let grid = grid(5, 1, &[1, 1, 0, 1, 1]);
    assert_eq!(found_cost(&grid, &query([2, 0], [0, 0])), 2000);
    assert_eq!(found_cost(&grid, &query([2, 0], [4, 0])), 2000);
    assert_refused(&grid, &query([0, 0], [4, 0]));
}

#[test]
fn links_with_blocked_ends_join_regions_through_a_blocked_tile() {
    let mut grid = grid(6, 1, &[1, 0, 0, 0, 1, 1]);
    for (from, to) in [([0, 0], [2, 0]), ([2, 0], [4, 0])] {
        grid.add_link(NavLink {
            blocked_ends: true,
            ..link(from, to, 0, 1)
        })
        .unwrap();
    }
    assert_eq!(found_cost(&grid, &query([0, 0], [2, 0])), 500);
    assert_eq!(found_cost(&grid, &query([0, 0], [5, 0])), 2000);
    assert_refused(&grid, &query([5, 0], [0, 0]));
}

#[test]
fn partial_ties_take_the_lower_cost_and_then_the_lower_index() {
    let mut costs = [1; 25];
    costs[12] = 0;
    let mut toward = query([0, 0], [2, 2]);
    toward.partial = true;
    let end = |costs: &[u8], query: &NavQuery| {
        let path = search(&grid(5, 5, costs), query).unwrap().path;
        let path = path.unwrap();
        assert!(path.partial);
        (path.goal, path.cost)
    };
    assert_eq!(end(&costs, &toward), ([2, 1], 2414));
    costs[7] = 2;
    toward.profile.area_costs[2] = 5;
    assert_eq!(end(&costs, &toward), ([1, 2], 2414));
}

#[test]
fn an_open_grid_expands_little_more_than_the_diagonal() {
    let mut grid = grid(30, 30, &[1; 900]);
    let mut across = query([0, 0], [29, 29]);
    let result = search(&grid, &across).unwrap();
    assert_eq!(result.path.unwrap().cost, 29 * 1414);
    assert!(result.expanded_nodes <= 60, "{}", result.expanded_nodes);
    // A link the profile forbids does not weaken the estimate.
    grid.add_link(link([0, 0], [29, 29], 1, 1)).unwrap();
    across.profile.link_mask = 1;
    let result = search(&grid, &across).unwrap();
    assert_eq!(result.path.unwrap().cost, 29 * 1414);
    assert!(result.expanded_nodes <= 60, "{}", result.expanded_nodes);
}

#[test]
fn mixed_area_costs_and_masked_links_match_the_independent_reference() {
    let mut found = 0;
    for seed in 1..=60u64 {
        let mut state = seed;
        let mut next = |bound: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) % bound
        };
        let mut costs: Vec<u8> = (0..64).map(|_| u8::try_from(next(4)).unwrap()).collect();
        costs[0] = 1;
        costs[63] = 1;
        let mut grid = grid(8, 8, &costs);
        for owner in 0..seed % 4 {
            let mut coordinate = || i32::try_from(next(8)).unwrap();
            let mut tile = || [coordinate(), coordinate()];
            let ends = (tile(), tile());
            grid.add_link(link(ends.0, ends.1, (owner % 2) as u8, owner))
                .unwrap();
        }
        let mut query = query([0, 0], [7, 7]);
        query.profile.area_costs[1] = 3;
        query.profile.area_costs[3] = 7;
        query.profile.link_mask = seed % 3;
        let result = search(&grid, &query).unwrap();
        let expected = reference_cost(&grid, &query);
        assert_eq!(result.path.map(|path| path.cost), expected, "seed {seed}");
        found += usize::from(expected.is_some());
    }
    assert!((10..60).contains(&found), "{found} of 60 reachable");
}
#[test]
fn a_blocked_start_that_is_the_goal_is_found() {
    let grid = row(&[0, 0, 1]);
    assert_eq!(
        search(&grid, &query([0, 0], [0, 0])).unwrap().status,
        SearchStatus::Found
    );
}

#[test]
fn a_link_leaves_a_blocked_start() {
    let mut grid = row(&[0, 0, 1]);
    grid.add_link(NavLink {
        blocked_ends: true,
        ..link([0, 0], [2, 0], 0, 1)
    })
    .unwrap();
    assert_eq!(
        search(&grid, &query([0, 0], [2, 0])).unwrap().status,
        SearchStatus::Found
    );
}

#[test]
fn a_route_walks_off_a_blocked_link_end() {
    let mut grid = row(&[1, 0, 0, 1]);
    grid.add_link(NavLink {
        blocked_ends: true,
        ..link([0, 0], [2, 0], 0, 1)
    })
    .unwrap();
    assert_eq!(
        search(&grid, &query([0, 0], [3, 0])).unwrap().status,
        SearchStatus::Found
    );
}

#[test]
fn labels_are_kept_until_a_tile_changes_between_blocked_and_open() {
    let mut grid = grid(3, 1, &[1, 0, 1]);
    let snapshot = grid.clone();
    let labels = grid.region_sector_ptrs();
    let kept = |grid: &NavGrid| std::sync::Arc::ptr_eq(&grid.region_sector_ptrs()[0], &labels[0]);
    assert!(kept(&snapshot));
    let first = NavRect {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    };
    grid.update(first, &[5]).unwrap();
    grid.add_link(link([0, 0], [2, 0], 0, 1)).unwrap();
    assert!(kept(&grid));
    let middle = NavRect { x: 1, ..first };
    grid.update(middle, &[1]).unwrap();
    assert_eq!(grid.region_labels(), [1, 1, 1]);
    assert_eq!(snapshot.region_labels(), [1, 0, 2]);
}

/// The early refusal must agree with a full search that never uses it, including around blocked tiles.
#[test]
fn early_refusal_agrees_with_a_full_search_on_generated_grids() {
    let mut state = 7u32;
    let mut random = |limit: u32| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 16) % limit
    };
    let (mut found, mut refused) = (0, 0);
    for _ in 0..3000 {
        let costs: Vec<u8> = (0..20).map(|_| u8::from(random(5) > 1)).collect();
        let mut grid = grid(5, 4, &costs);
        let mut point = || [random(5).cast_signed(), random(4).cast_signed()];
        let ends: Vec<_> = (0..4).map(|_| (point(), point())).collect();
        let (start, goal) = (point(), point());
        for (from, to) in ends {
            let mut link = link(from, to, u8::try_from(random(2)).unwrap(), 1);
            link.blocked_ends = random(2) == 0;
            grid.add_link(link).unwrap();
        }
        let mut query = query(start, goal);
        query.profile.link_mask = 1;
        let refusal = search(&grid, &query).unwrap();
        query.partial = true;
        let full = search(&grid, &query).unwrap();
        assert_eq!(refusal.status, full.status, "{grid:?} {query:?}");
        if refusal.status == SearchStatus::Found {
            found += 1;
        } else {
            assert_eq!(refusal.expanded_nodes, 0);
            refused += 1;
        }
    }
    assert!(
        found > 500 && refused > 500,
        "{found} found, {refused} refused"
    );
}

/// The link starts behind the unit, so an estimate that ignored links would settle for walking straight to the goal.
#[test]
fn a_cheap_link_behind_the_start_beats_walking_straight_to_the_goal() {
    let mut grid = grid(16, 1, &[1; 16]);
    grid.add_link(link([0, 0], [15, 0], 0, 1)).unwrap();
    let query = query([5, 0], [15, 0]);
    assert_eq!(found_cost(&grid, &query), 5500);
    assert_eq!(reference_cost(&grid, &query), Some(5500));
}

/// `[1, 6]` and `[3, 2]` are equally near the goal and cost the same to reach. The estimate expands `[1, 6]` first, but
/// `[3, 2]` has the lower index.
#[test]
fn a_partial_tie_does_not_depend_on_the_expansion_order() {
    let mut costs = [0; 49];
    for [x, y] in [
        [0, 2],
        [1, 2],
        [2, 2],
        [3, 2],
        [0, 3],
        [1, 3],
        [0, 4],
        [0, 5],
        [1, 5],
        [0, 6],
        [1, 6],
        [6, 6],
    ] {
        costs[y * 7 + x] = 1;
    }
    let grid = grid(7, 7, &costs);
    let mut query = query([0, 3], [6, 6]);
    query.partial = true;
    let result = search(&grid, &query).unwrap();
    assert_eq!(result.status, SearchStatus::Unreachable);
    let path = result.path.unwrap();
    assert_eq!((path.goal, path.cost), ([3, 2], 3414));
}
