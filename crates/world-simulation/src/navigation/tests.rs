use super::*;

fn grid(width: usize, height: usize, costs: &[u8]) -> NavGrid {
    NavGrid::new(1.0, [0, 0], width, height, costs).unwrap()
}

fn query(start: [i32; 2], goals: &[[i32; 2]]) -> NavQuery {
    NavQuery {
        start,
        goals: goals.to_vec(),
        profile: NavProfile::default(),
        circle: None,
        partial: false,
    }
}

fn link(from: [i32; 2], to: [i32; 2], cost: u64, kind: u8, owner: u64) -> NavLink {
    NavLink {
        from,
        to,
        cost,
        kind,
        owner,
        blocked_ends: false,
    }
}

#[test]
fn path_avoids_wall_and_diagonal_corner() {
    let mut costs = [1; 25];
    costs[2 + 5] = 0;
    costs[2 + 2 * 5] = 0;
    let grid = grid(5, 5, &costs);
    let path = search(&grid, &query([1, 1], &[[3, 3]]))
        .unwrap()
        .path
        .unwrap();
    assert_eq!(path.goal, [3, 3]);
    assert!(
        path.points
            .iter()
            .all(|point| grid.cost(*point).unwrap() > 0)
    );
    assert!(!path.points.windows(2).any(|step| {
        (step[0][0] - step[1][0]).abs() == 1
            && (step[0][1] - step[1][1]).abs() == 1
            && step[1] == [2, 2]
    }));
}

#[test]
fn unreachable_goal_is_refused_without_expansion_and_partial_is_nearest() {
    let mut costs = [1; 25];
    for [x, y] in [[2, 1], [1, 2], [3, 2], [2, 3]] {
        costs[x + y * 5] = 0;
    }
    let grid = grid(5, 5, &costs);
    let result = search(&grid, &query([0, 0], &[[2, 2]])).unwrap();
    assert_eq!(result.status, SearchStatus::Unreachable);
    assert_eq!(result.expanded_nodes, 0);
    let mut partial = query([0, 0], &[[2, 2]]);
    partial.partial = true;
    let path = search(&grid, &partial).unwrap().path.unwrap();
    assert!(path.partial);
    assert_eq!(path.points.last().copied(), Some([1, 1]));
}

#[test]
fn budget_exhaustion_is_distinct_and_keeps_nearest_partial_path() {
    let grid = grid(8, 1, &[1; 8]);
    let mut limited = query([0, 0], &[[7, 0]]);
    limited.profile.node_budget = 3;
    limited.partial = true;
    let result = search(&grid, &limited).unwrap();
    assert_eq!(result.status, SearchStatus::BudgetExhausted);
    let path = result.path.unwrap();
    assert!(path.partial);
    assert_eq!(path.goal, [2, 0]);
    assert_eq!(result.expanded_nodes, 3);
}

#[test]
fn several_goals_choose_cheapest_reachable_goal() {
    let mut costs = [1; 14];
    costs[2] = 0;
    let grid = grid(7, 2, &costs);
    let result = search(&grid, &query([0, 0], &[[2, 0], [6, 0], [4, 0]])).unwrap();
    let path = result.path.unwrap();
    assert_eq!(path.goal, [4, 0]);
    assert_eq!(path.cost, 4828);
}

#[test]
fn directed_links_allow_forward_search_and_reject_reverse() {
    let mut costs = [0; 5];
    costs[0] = 1;
    costs[4] = 1;
    let mut grid = grid(5, 1, &costs);
    grid.add_link(NavLink {
        blocked_ends: true,
        ..link([0, 0], [4, 0], 25, 1, 8)
    })
    .unwrap();
    assert_eq!(
        search(&grid, &query([0, 0], &[[4, 0]]))
            .unwrap()
            .path
            .unwrap()
            .cost,
        25
    );
    let reverse = search(&grid, &query([4, 0], &[[0, 0]])).unwrap();
    assert_eq!(reverse.status, SearchStatus::Unreachable);
}

#[test]
fn several_goals_find_single_reachable_one_through_directed_link() {
    let mut costs = [0; 5];
    costs[0] = 1;
    costs[4] = 1;
    let mut grid = grid(5, 1, &costs);
    grid.add_link(link([0, 0], [4, 0], 7, 0, 1)).unwrap();
    assert_eq!(
        search(&grid, &query([0, 0], &[[2, 0], [4, 0]]))
            .unwrap()
            .path
            .unwrap()
            .goal,
        [4, 0]
    );
}

#[test]
fn link_chain_respects_owner_removal() {
    let mut costs = [0; 5];
    for index in [0, 2, 4] {
        costs[index] = 1;
    }
    let mut grid = grid(5, 1, &costs);
    grid.add_link(link([0, 0], [2, 0], 3, 0, 10)).unwrap();
    grid.add_link(link([2, 0], [4, 0], 4, 0, 20)).unwrap();
    assert!(
        search(&grid, &query([0, 0], &[[4, 0]]))
            .unwrap()
            .path
            .is_some()
    );
    grid.remove_owner(20);
    assert_eq!(
        search(&grid, &query([0, 0], &[[4, 0]])).unwrap().status,
        SearchStatus::Unreachable
    );
}

#[test]
fn circle_limits_search_to_positions_inside_the_boundary() {
    let grid = NavGrid::new(2.0, [10, 20], 4, 1, &[1; 4]).unwrap();
    let mut query = query([10, 20], &[[13, 20]]);
    query.circle = Some(NavCircle {
        center: [3.0, 1.0],
        radius: 2.1,
    });
    assert_eq!(
        search(&grid, &query).unwrap().status,
        SearchStatus::Unreachable
    );
}

#[test]
fn blocked_start_can_exit_and_goal_equal_start_is_reachable() {
    let grid = grid(3, 1, &[0, 1, 1]);
    let path = search(&grid, &query([0, 0], &[[2, 0]]))
        .unwrap()
        .path
        .unwrap();
    assert_eq!(path.cost, 2000);
    assert_eq!(
        search(&grid, &query([0, 0], &[[0, 0]]))
            .unwrap()
            .path
            .unwrap()
            .cost,
        0
    );
}

#[test]
fn blocked_start_link_and_closed_diagonal_corners_share_reachability_rule() {
    let mut grid = grid(3, 3, &[0, 1, 0, 1, 0, 0, 0, 0, 1]);
    grid.add_link(NavLink {
        blocked_ends: true,
        ..link([0, 0], [2, 2], 9, 0, 1)
    })
    .unwrap();
    assert_eq!(
        search(&grid, &query([0, 0], &[[2, 2]]))
            .unwrap()
            .path
            .unwrap()
            .cost,
        9
    );
}

#[test]
fn area_cost_detour_and_expensive_crossing_are_optimal() {
    let mut costs = [1; 9];
    costs[4] = 5;
    let grid = grid(3, 3, &costs);
    let mut profile = NavProfile::default();
    profile.area_costs[5] = 5;
    let path = search(
        &grid,
        &NavQuery {
            profile: profile.clone(),
            ..query([0, 1], &[[2, 1]])
        },
    )
    .unwrap()
    .path
    .unwrap();
    assert!(!path.points.contains(&[1, 1]));
    assert_eq!(path.cost, 2828);
    let mut profile = NavProfile::default();
    profile.area_costs[5] = 1;
    let direct = search(
        &grid,
        &NavQuery {
            profile,
            ..query([0, 1], &[[2, 1]])
        },
    )
    .unwrap()
    .path
    .unwrap();
    assert_eq!(direct.cost, 2000);
}

#[test]
fn profile_mask_and_link_end_blocking_are_enforced() {
    let mut grid = grid(3, 1, &[1, 0, 1]);
    grid.add_link(NavLink {
        blocked_ends: true,
        ..link([0, 0], [2, 0], 11, 3, 9)
    })
    .unwrap();
    assert_eq!(
        search(&grid, &query([0, 0], &[[2, 0]]))
            .unwrap()
            .path
            .unwrap()
            .cost,
        11
    );
    let mut blocked = query([0, 0], &[[2, 0]]);
    blocked.profile.link_mask = 0;
    assert_eq!(
        search(&grid, &blocked).unwrap().status,
        SearchStatus::Unreachable
    );
    grid.remove_owner(9);
    assert_eq!(
        search(&grid, &query([0, 0], &[[2, 0]])).unwrap().status,
        SearchStatus::Unreachable
    );
}

#[test]
fn large_profile_cannot_cross_gap_and_gate_mask_controls_region() {
    let mut grid = grid(3, 1, &[1, 0, 1]);
    assert_eq!(
        search(&grid, &query([0, 0], &[[2, 0]])).unwrap().status,
        SearchStatus::Unreachable
    );
    grid.add_link(link([0, 0], [2, 0], 10, 2, 1)).unwrap();
    let mut profile = query([0, 0], &[[2, 0]]).profile;
    profile.link_mask = 1 << 2;
    assert!(
        search(
            &grid,
            &NavQuery {
                profile: profile.clone(),
                ..query([0, 0], &[[2, 0]])
            }
        )
        .unwrap()
        .path
        .is_some()
    );
    profile.link_mask = 0;
    assert_eq!(
        search(
            &grid,
            &NavQuery {
                profile,
                ..query([0, 0], &[[2, 0]])
            }
        )
        .unwrap()
        .status,
        SearchStatus::Unreachable
    );
}

#[test]
fn flood_uses_cost_limit_and_search_never_prefers_costly_area_without_reason() {
    let grid = grid(3, 3, &[1; 9]);
    let reached = flood(&grid, [0, 0], 1414, &NavProfile::default()).unwrap();
    assert!(
        !reached
            .iter()
            .any(|(point, cost)| *point == [2, 2] && *cost == 2828)
    );
    assert!(
        reached
            .iter()
            .any(|(point, cost)| *point == [1, 1] && *cost == 1414)
    );
}

#[test]
fn link_shortcut_is_cheapest_and_matches_search_cost() {
    let mut grid = grid(5, 1, &[1; 5]);
    grid.add_link(link([0, 0], [4, 0], 1, 0, 1)).unwrap();
    let path = search(&grid, &query([0, 0], &[[4, 0]]))
        .unwrap()
        .path
        .unwrap();
    assert_eq!(path.cost, 1);
    assert_eq!(path.links.len(), 1);
}

#[test]
fn shortening_preserves_link_boundaries_cost_safety_and_length() {
    let mut grid = grid(5, 3, &[1; 15]);
    grid.add_link(link([0, 1], [2, 1], 1, 0, 1)).unwrap();
    let path = search(&grid, &query([0, 1], &[[4, 1]]))
        .unwrap()
        .path
        .unwrap();
    assert_eq!(path.cost, 2001);
    assert!((path.length - 2.0).abs() < 1e-6, "{}", path.length);
    assert_eq!(path.links.len(), 1);
    assert!(path.links[0].point_index < path.points.len());
}

#[test]
fn blocked_on_checks_new_blocked_tiles_links_and_diagonal_sides() {
    let base = grid(3, 3, &[1; 9]);
    let path = search(&base, &query([0, 0], &[[2, 2]]))
        .unwrap()
        .path
        .unwrap();
    let mut changed = base.clone();
    changed
        .update(
            NavRect {
                x: 1,
                y: 0,
                width: 1,
                height: 1,
            },
            &[0],
        )
        .unwrap();
    assert!(path.blocked_on(&changed));
    let mut linked_grid = grid(3, 1, &[1; 3]);
    linked_grid.add_link(link([0, 0], [2, 0], 1, 0, 2)).unwrap();
    let link_path = search(&linked_grid, &query([0, 0], &[[2, 0]]))
        .unwrap()
        .path
        .unwrap();
    linked_grid.remove_owner(2);
    assert!(link_path.blocked_on(&linked_grid));
}

#[test]
fn cheap_snapshot_and_revision_survive_updates() {
    let mut grid = grid(4, 2, &[1; 8]);
    let snapshot = grid.clone();
    grid.update(
        NavRect {
            x: 2,
            y: 1,
            width: 1,
            height: 1,
        },
        &[0],
    )
    .unwrap();
    assert_eq!(snapshot.cost([2, 1]), Some(1));
    assert_eq!(snapshot.revision(), 0);
    assert_eq!(grid.cost([2, 1]), Some(0));
    assert_eq!(grid.revision(), 1);
    let path = search(&snapshot, &query([0, 0], &[[3, 1]]))
        .unwrap()
        .path
        .unwrap();
    assert_eq!(path.revision, 0);
}

#[test]
fn invalid_inputs_return_errors_without_panicking() {
    assert!(matches!(
        NavGrid::new(0.0, [0, 0], 1, 1, &[1]),
        Err(NavError::InvalidGrid)
    ));
    assert!(matches!(
        NavGrid::new(1.0, [i32::MAX, 0], 2, 1, &[1, 1]),
        Err(NavError::InvalidGrid)
    ));
    let mut grid = grid(2, 2, &[1; 4]);
    assert!(matches!(
        grid.update(
            NavRect {
                x: 2,
                y: 0,
                width: 1,
                height: 1
            },
            &[1]
        ),
        Err(NavError::InvalidUpdate)
    ));
    assert!(matches!(
        grid.update(
            NavRect {
                x: 0,
                y: 0,
                width: 1,
                height: 1
            },
            &[]
        ),
        Err(NavError::InvalidUpdate)
    ));
    assert!(matches!(
        grid.add_link(link([0, 0], [2, 0], 1, 0, 0)),
        Err(NavError::InvalidLink)
    ));
    assert_eq!(search(&grid, &query([0, 0], &[])), Err(NavError::NoGoals));
    assert_eq!(
        search(&grid, &query([9, 0], &[[0, 0]])),
        Err(NavError::OutsideGrid)
    );
    let mut bad_profile = query([0, 0], &[[1, 1]]);
    bad_profile.profile.area_costs.clear();
    assert_eq!(search(&grid, &bad_profile), Err(NavError::InvalidProfile));
    let mut bad_circle = query([0, 0], &[[1, 1]]);
    bad_circle.circle = Some(NavCircle {
        center: [0.0, 0.0],
        radius: f32::NAN,
    });
    assert_eq!(search(&grid, &bad_circle), Err(NavError::InvalidProfile));
}

#[test]
fn large_costs_and_edge_coordinates_do_not_overflow() {
    let grid = NavGrid::new(1.0, [i32::MAX - 2, i32::MIN], 3, 1, &[1; 3]).unwrap();
    assert_eq!(grid.position(2), [i32::MAX, i32::MIN]);
    let mut profile = NavProfile::default();
    profile.area_costs[1] = u32::MAX;
    let path = search(
        &grid,
        &NavQuery {
            profile,
            ..query([i32::MAX - 2, i32::MIN], &[[i32::MAX, i32::MIN]])
        },
    )
    .unwrap()
    .path
    .unwrap();
    assert!(path.cost > 8_000_000_000_000);
}

#[test]
fn generated_grids_match_independent_reference_costs_and_ties_are_stable() {
    for seed in 1..=12u64 {
        let mut state = seed;
        let mut costs = [1; 25];
        for cost in &mut costs {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            if state % 7 == 0 {
                *cost = 0;
            }
        }
        costs[0] = 1;
        costs[24] = 1;
        let mut grid = grid(5, 5, &costs);
        if seed % 2 == 0 {
            grid.add_link(link([0, 0], [4, 4], 500, 0, seed)).unwrap();
        }
        let query = query([0, 0], &[[4, 4], [4, 0]]);
        let actual = search(&grid, &query).unwrap().path;
        let expected = reference_cost(&grid, &query);
        assert_eq!(
            actual.as_ref().map(|path| path.cost),
            expected,
            "seed {seed}"
        );
        assert_eq!(
            actual,
            search(&grid, &query).unwrap().path,
            "unstable seed {seed}"
        );
    }
}

/// Every move from a tile and its cost, written apart from the search's own rules.
fn reference_moves(grid: &NavGrid, query: &NavQuery, point: [i32; 2]) -> Vec<([i32; 2], u64)> {
    let area = |tile: [i32; 2]| grid.cost(tile).filter(|area| *area > 0);
    let mut moves = Vec::new();
    for (dx, dy, base) in [
        (0, 1, 1000u64),
        (1, 0, 1000),
        (0, -1, 1000),
        (-1, 0, 1000),
        (1, 1, 1414),
        (1, -1, 1414),
        (-1, 1, 1414),
        (-1, -1, 1414),
    ] {
        let (Some(x), Some(y)) = (point[0].checked_add(dx), point[1].checked_add(dy)) else {
            continue;
        };
        let sides_open = area([x, point[1]]).is_some() && area([point[0], y]).is_some();
        if let Some(area) = area([x, y]).filter(|_| base == 1000 || sides_open) {
            let factor = query.profile.area_costs[usize::from(area)];
            moves.push(([x, y], base * u64::from(factor)));
        }
    }
    let linked = grid.links().iter().filter(|link| {
        link.from == point
            && query.profile.link_mask & (1 << link.kind) != 0
            && (link.blocked_ends || area(link.to).is_some())
    });
    moves.extend(linked.map(|link| (link.to, link.cost)));
    moves
}

pub(super) fn reference_cost(grid: &NavGrid, query: &NavQuery) -> Option<u64> {
    let mut distances = std::collections::BTreeMap::from([(query.start, 0u64)]);
    let mut pending = vec![query.start];
    while let Some(point) = pending.pop() {
        let cost = distances[&point];
        for (next, step) in reference_moves(grid, query, point) {
            if distances.get(&next).is_none_or(|old| cost + step < *old) {
                distances.insert(next, cost + step);
                pending.push(next);
            }
        }
    }
    query
        .goals
        .iter()
        .filter_map(|goal| distances.get(goal).copied())
        .min()
}

#[test]
fn diagonal_step_needs_both_side_tiles() {
    let grid = grid(3, 3, &[1, 0, 1, 1, 1, 1, 1, 1, 1]);
    let path = search(&grid, &query([0, 0], &[[1, 1]]))
        .unwrap()
        .path
        .unwrap();
    assert_eq!(path.cost, 2000);
}

#[test]
fn flood_returns_exactly_the_tiles_within_the_distance() {
    let grid = grid(3, 3, &[1; 9]);
    let mut reached = flood(&grid, [0, 0], 1414, &NavProfile::default()).unwrap();
    reached.sort_unstable();
    assert_eq!(
        reached,
        [([0, 0], 0), ([0, 1], 1000), ([1, 0], 1000), ([1, 1], 1414)]
    );
}

#[test]
fn shortening_removes_points_but_keeps_the_search_cost() {
    let grid = grid(5, 3, &[1; 15]);
    let path = search(&grid, &query([0, 0], &[[4, 2]]))
        .unwrap()
        .path
        .unwrap();
    assert_eq!(path.points, [[0, 0], [4, 2]]);
    assert_eq!(path.cost, 4828);
    assert!((path.length - 20f64.sqrt()).abs() < 1e-6);
}

#[test]
fn shortening_stays_out_of_costlier_tiles_and_blocked_corners() {
    let mut costs = [1; 15];
    costs[1..4].fill(5);
    let costly = grid(5, 3, &costs);
    let mut around = query([0, 0], &[[4, 0]]);
    around.profile.area_costs[5] = 5;
    let path = search(&costly, &around).unwrap().path.unwrap();
    assert_eq!(path.cost, 4828);
    assert!((path.length - (2.0 + 8f64.sqrt())).abs() < 1e-6);

    let walled = grid(3, 3, &[1, 0, 1, 1, 1, 1, 1, 1, 1]);
    let path = search(&walled, &query([0, 0], &[[2, 1]]))
        .unwrap()
        .path
        .unwrap();
    assert_eq!(path.cost, 3000);
    assert!((path.length - 3.0).abs() < 1e-6);
}

#[test]
fn a_blocked_start_cannot_leave_through_a_closed_corner() {
    let grid = grid(2, 2, &[0, 0, 0, 1]);
    let result = search(&grid, &query([0, 0], &[[1, 1]])).unwrap();
    assert_eq!(result.status, SearchStatus::Unreachable);
    assert_eq!(result.expanded_nodes, 0);
}

#[test]
fn a_partial_path_with_an_allowed_link_still_ends_nearest_the_goal() {
    let mut grid = grid(7, 1, &[1, 1, 1, 1, 1, 0, 1]);
    grid.add_link(link([0, 0], [1, 0], 5, 0, 1)).unwrap();
    let mut partial = query([0, 0], &[[6, 0]]);
    partial.partial = true;
    let path = search(&grid, &partial).unwrap().path.unwrap();
    assert!(path.partial);
    assert_eq!(path.points.last(), Some(&[4, 0]));
}

#[test]
fn a_link_onto_a_blocked_tile_needs_blocked_ends_and_does_not_block_its_path() {
    let mut closed = grid(3, 1, &[1, 1, 0]);
    let mut open = closed.clone();
    closed.add_link(link([0, 0], [2, 0], 5, 0, 1)).unwrap();
    let refused = search(&closed, &query([0, 0], &[[2, 0]])).unwrap();
    assert_eq!(refused.status, SearchStatus::Unreachable);
    open.add_link(NavLink {
        blocked_ends: true,
        ..link([0, 0], [2, 0], 5, 0, 1)
    })
    .unwrap();
    let path = search(&open, &query([0, 0], &[[2, 0]]))
        .unwrap()
        .path
        .unwrap();
    assert!(!path.blocked_on(&open));
}

#[test]
fn blocked_on_follows_the_shortened_segment_and_ignores_other_tiles() {
    let grid = grid(5, 3, &[1; 15]);
    let path = search(&grid, &query([0, 0], &[[4, 2]]))
        .unwrap()
        .path
        .unwrap();
    let mut elsewhere = grid.clone();
    elsewhere
        .update(
            NavRect {
                x: 0,
                y: 2,
                width: 1,
                height: 1,
            },
            &[0],
        )
        .unwrap();
    assert!(!path.blocked_on(&elsewhere));
    let mut crossed = grid.clone();
    crossed
        .update(
            NavRect {
                x: 2,
                y: 1,
                width: 1,
                height: 1,
            },
            &[0],
        )
        .unwrap();
    assert!(path.blocked_on(&crossed));
}

#[test]
fn a_circle_keeps_the_search_away_from_a_far_opening() {
    let mut costs = [1; 25];
    for y in 0..4 {
        costs[2 + y * 5] = 0;
    }
    let grid = grid(5, 5, &costs);
    let mut around = query([0, 0], &[[4, 0]]);
    assert_eq!(search(&grid, &around).unwrap().status, SearchStatus::Found);
    around.circle = Some(NavCircle {
        center: [2.5, 0.5],
        radius: 3.0,
    });
    let limited = search(&grid, &around).unwrap();
    assert_eq!(limited.status, SearchStatus::Unreachable);
    assert!(limited.path.is_none());
}

#[test]
fn regions_follow_tile_and_link_changes() {
    let mut grid = grid(3, 1, &[1; 3]);
    let across = query([0, 0], &[[2, 0]]);
    let middle = NavRect {
        x: 1,
        y: 0,
        width: 1,
        height: 1,
    };
    let status = |grid: &NavGrid| search(grid, &across).unwrap().status;
    assert_eq!(status(&grid), SearchStatus::Found);
    grid.update(middle, &[0]).unwrap();
    assert_eq!(status(&grid), SearchStatus::Unreachable);
    grid.add_link(link([0, 0], [2, 0], 9, 0, 4)).unwrap();
    assert_eq!(status(&grid), SearchStatus::Found);
    grid.remove_owner(4);
    assert_eq!(status(&grid), SearchStatus::Unreachable);
    grid.update(middle, &[1]).unwrap();
    assert_eq!(status(&grid), SearchStatus::Found);
}

#[test]
fn the_estimate_scales_with_the_lowest_area_cost() {
    let grid = grid(9, 9, &[1; 81]);
    let plain = query([0, 4], &[[8, 4]]);
    let mut scaled = plain.clone();
    scaled.profile.area_costs.fill(3);
    let (plain, scaled) = (
        search(&grid, &plain).unwrap(),
        search(&grid, &scaled).unwrap(),
    );
    assert_eq!(scaled.path.unwrap().cost, 3 * plain.path.unwrap().cost);
    assert_eq!(scaled.expanded_nodes, plain.expanded_nodes);
}

#[test]
fn mixed_areas_and_scattered_links_match_the_reference_cost() {
    for seed in 1..=40u64 {
        let mut state = seed;
        let mut next = |bound: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) % bound
        };
        let mut costs: Vec<u8> = (0..49).map(|_| u8::try_from(next(4)).unwrap()).collect();
        costs[0] = 1;
        let mut coordinate = || i32::try_from(next(7)).unwrap();
        let ends: Vec<[i32; 2]> = (0..8).map(|_| [coordinate(), coordinate()]).collect();
        for [x, y] in &ends {
            costs[usize::try_from(x + y * 7).unwrap()] = 2;
        }
        let mut grid = grid(7, 7, &costs);
        for (owner, pair) in ends.chunks(2).enumerate() {
            grid.add_link(link(pair[0], pair[1], 1 + next(4000), 0, owner as u64))
                .unwrap();
        }
        let mut query = query([0, 0], &[[6, 6], [6, 0]]);
        query.profile.area_costs[2] = 3;
        query.profile.area_costs[3] = 7;
        let found = search(&grid, &query).unwrap().path.map(|path| path.cost);
        assert_eq!(found, reference_cost(&grid, &query), "seed {seed}");
    }
}

#[test]
fn a_circle_is_measured_in_tile_size_units_from_the_grid_corner() {
    let mut costs = [1; 25];
    for y in 0..4 {
        costs[2 + y * 5] = 0;
    }
    let grid = NavGrid::new(2.0, [10, 20], 5, 5, &costs).unwrap();
    let mut around = query([10, 20], &[[14, 20]]);
    around.circle = Some(NavCircle {
        center: [5.0, 1.0],
        radius: 6.0,
    });
    let limited = search(&grid, &around).unwrap();
    assert_eq!(limited.status, SearchStatus::Unreachable);
    assert!(limited.expanded_nodes > 0);
    around.circle = Some(NavCircle {
        center: [5.0, 1.0],
        radius: 10.0,
    });
    assert_eq!(search(&grid, &around).unwrap().status, SearchStatus::Found);
}

#[test]
fn the_node_budget_counts_the_goal_and_gives_no_path_unless_partial() {
    let grid = grid(8, 1, &[1; 8]);
    let mut limited = query([0, 0], &[[7, 0]]);
    limited.profile.node_budget = 7;
    let short = search(&grid, &limited).unwrap();
    assert_eq!(short.status, SearchStatus::BudgetExhausted);
    assert_eq!(short.expanded_nodes, 7);
    assert!(short.path.is_none());
    limited.profile.node_budget = 8;
    let enough = search(&grid, &limited).unwrap();
    assert_eq!(enough.status, SearchStatus::Found);
    assert_eq!(enough.expanded_nodes, 8);
}
