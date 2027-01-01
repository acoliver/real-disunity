use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use super::regions::reaches_a_goal;
use super::segment::{segment_accepts, shortened};
use super::{NavError, NavGrid, NavLink};

/// Circular query boundary measured from the grid's first outer corner in tile-size units.
/// Region-based early refusal deliberately ignores this circle; the search applies it to movement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavCircle {
    pub center: [f32; 2],
    pub radius: f32,
}

/// Area multipliers, permitted one-way link kinds, and the maximum expanded nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavProfile {
    pub area_costs: Vec<u32>,
    pub link_mask: u64,
    pub node_budget: usize,
}

impl Default for NavProfile {
    fn default() -> Self {
        Self {
            area_costs: vec![1; 256],
            link_mask: u64::MAX,
            node_budget: usize::MAX,
        }
    }
}

/// One synchronous search request. Partial routes can explore the full reachable region.
#[derive(Clone, Debug, PartialEq)]
pub struct NavQuery {
    pub start: [i32; 2],
    pub goals: Vec<[i32; 2]>,
    pub profile: NavProfile,
    pub circle: Option<NavCircle>,
    pub partial: bool,
}

/// A directed link traversed by a path and its destination point index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathLink {
    pub link: NavLink,
    pub point_index: usize,
}

/// Why a search ended. Budget exhaustion is distinct from an unreachable goal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchStatus {
    Found,
    Unreachable,
    BudgetExhausted,
}

/// A path, status and work count for one search.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchResult {
    pub path: Option<NavPath>,
    pub status: SearchStatus,
    pub expanded_nodes: usize,
}

/// The returned route, preserving its original search cost separately from geometric length.
#[derive(Clone, Debug, PartialEq)]
pub struct NavPath {
    pub points: Vec<[i32; 2]>,
    pub links: Vec<PathLink>,
    pub cost: u64,
    pub length: f64,
    pub goal: [i32; 2],
    pub partial: bool,
    pub revision: u64,
}

impl NavPath {
    /// Reports whether remaining path geometry or a traversed link is invalid on a newer grid.
    pub fn blocked_on(&self, grid: &NavGrid) -> bool {
        if self
            .links
            .iter()
            .any(|path_link| !grid.links().contains(&path_link.link))
        {
            return true;
        }
        let link_to = |index: usize| self.links.iter().find(|link| link.point_index == index);
        self.points.windows(2).enumerate().any(|(index, pair)| {
            if let Some(PathLink { link, .. }) = link_to(index + 1) {
                return !(link.blocked_ends
                    || (tile_open(grid, link.from) && tile_open(grid, link.to)));
            }
            // A step may touch a blocked tile only at the path's start or at an end of a link that allows it.
            let allowed = [
                index == 0 || link_to(index).is_some_and(|link| link.link.blocked_ends),
                link_to(index + 2).is_some_and(|link| link.link.blocked_ends),
            ];
            !segment_accepts(pair[0], pair[1], |tile| {
                tile_open(grid, tile)
                    || (allowed[0] && tile == pair[0])
                    || (allowed[1] && tile == pair[1])
            })
        })
    }
}

/// How the search arrived at a tile.
struct Arrival {
    from: [i32; 2],
    link: Option<NavLink>,
}

fn valid_profile(profile: &NavProfile) -> bool {
    profile.area_costs.len() == 256 && profile.area_costs.iter().all(|cost| *cost > 0)
}

fn validate(grid: &NavGrid, query: &NavQuery) -> Result<(), NavError> {
    if query.goals.is_empty() {
        return Err(NavError::NoGoals);
    }
    if grid.index(query.start).is_none()
        || query.goals.iter().any(|goal| grid.index(*goal).is_none())
    {
        return Err(NavError::OutsideGrid);
    }
    if !valid_profile(&query.profile)
        || query.circle.is_some_and(|circle| {
            !circle.radius.is_finite()
                || circle.radius < 0.0
                || circle.center.iter().any(|value| !value.is_finite())
        })
    {
        return Err(NavError::InvalidProfile);
    }
    Ok(())
}

fn tile_open(grid: &NavGrid, point: [i32; 2]) -> bool {
    grid.cost(point).is_some_and(|cost| cost > 0)
}

fn inside(grid: &NavGrid, point: [i32; 2], circle: Option<NavCircle>) -> bool {
    let Some(circle) = circle else {
        return true;
    };
    let x = (f64::from(point[0]) - f64::from(grid.origin()[0]) + 0.5) * f64::from(grid.tile_size());
    let y = (f64::from(point[1]) - f64::from(grid.origin()[1]) + 0.5) * f64::from(grid.tile_size());
    (x - f64::from(circle.center[0])).powi(2) + (y - f64::from(circle.center[1])).powi(2)
        <= f64::from(circle.radius).powi(2)
}

fn step_cost(grid: &NavGrid, point: [i32; 2], base: u64, profile: &NavProfile) -> Option<u64> {
    let cost = grid.cost(point)?;
    base.checked_mul(u64::from(*profile.area_costs.get(cost as usize)?))
}

fn diagonal_sides_blocked(grid: &NavGrid, from: [i32; 2], to: [i32; 2]) -> bool {
    let diagonal = from[0].abs_diff(to[0]) == 1 && from[1].abs_diff(to[1]) == 1;
    diagonal && !(tile_open(grid, [to[0], from[1]]) && tile_open(grid, [from[0], to[1]]))
}

/// Ordinary steps from a tile, with their cost before the area cost. The target must be open, and for a diagonal step both
/// tiles beside it too.
pub(super) fn steps(grid: &NavGrid, point: [i32; 2]) -> impl Iterator<Item = ([i32; 2], u64)> {
    [
        (0, 1, 1000),
        (1, 0, 1000),
        (0, -1, 1000),
        (-1, 0, 1000),
        (1, 1, 1414),
        (1, -1, 1414),
        (-1, 1, 1414),
        (-1, -1, 1414),
    ]
    .into_iter()
    .filter_map(move |(dx, dy, base)| {
        let next = [point[0].checked_add(dx)?, point[1].checked_add(dy)?];
        (tile_open(grid, next) && !diagonal_sides_blocked(grid, point, next))
            .then_some((next, base))
    })
}

/// Whether a link's kind is allowed and its ends are open, or it works on blocked tiles.
pub(super) fn link_usable(grid: &NavGrid, link: &NavLink, profile: &NavProfile) -> bool {
    profile.link_mask & (1u64 << link.kind) != 0
        && (link.blocked_ends || (tile_open(grid, link.from) && tile_open(grid, link.to)))
}

fn neighbours(
    grid: &NavGrid,
    point: [i32; 2],
    profile: &NavProfile,
    circle: Option<NavCircle>,
) -> Vec<([i32; 2], u64, Option<NavLink>)> {
    let walked = steps(grid, point)
        .filter_map(|(next, base)| Some((next, step_cost(grid, next, base, profile)?, None)));
    let linked = grid
        .links_from(point)
        .iter()
        .filter(|link| link_usable(grid, link, profile))
        .map(|link| (link.to, link.cost, Some(link.clone())));
    let mut output: Vec<_> = walked
        .chain(linked)
        .filter(|(next, _, _)| inside(grid, *next, circle))
        .collect();
    output.sort_by_key(|(next, cost, link)| {
        (
            grid.index(*next).unwrap_or(usize::MAX),
            *cost,
            link.is_some(),
        )
    });
    output
}

fn nearness(point: [i32; 2], goals: &[[i32; 2]]) -> u128 {
    goals
        .iter()
        .map(|goal| {
            let dx = u128::from(point[0].abs_diff(goal[0]));
            let dy = u128::from(point[1].abs_diff(goal[1]));
            dx * dx + dy * dy
        })
        .min()
        .unwrap_or(u128::MAX)
}

fn build_path(
    grid: &NavGrid,
    previous: &BTreeMap<[i32; 2], Arrival>,
    query: &NavQuery,
    goal: [i32; 2],
    cost: u64,
    partial: bool,
) -> NavPath {
    let mut points = vec![goal];
    let mut links = Vec::new();
    let mut current = goal;
    while current != query.start {
        let Some(Arrival { from, link }) = previous.get(&current) else {
            break;
        };
        if let Some(link) = link {
            links.push(PathLink {
                link: link.clone(),
                point_index: points.len(),
            });
        }
        current = *from;
        points.push(current);
    }
    points.reverse();
    for path_link in &mut links {
        path_link.point_index = points
            .iter()
            .position(|point| *point == path_link.link.to)
            .unwrap_or(0);
    }
    links.reverse();
    let link_ends: Vec<usize> = links.iter().map(|link| link.point_index).collect();
    let kept = shortened(&points, &link_ends, |tile| {
        let area = grid.cost(tile).filter(|area| *area > 0)?;
        inside(grid, tile, query.circle).then(|| query.profile.area_costs[usize::from(area)])
    });
    for link in &mut links {
        // Both ends of a link are always kept.
        link.point_index = kept.partition_point(|index| *index < link.point_index);
    }
    let points: Vec<_> = kept.into_iter().map(|index| points[index]).collect();
    let length = points
        .windows(2)
        .map(|pair| {
            if links
                .iter()
                .any(|link| pair[0] == link.link.from && pair[1] == link.link.to)
            {
                return 0.0;
            }
            let dx = f64::from(pair[1][0]) - f64::from(pair[0][0]);
            let dy = f64::from(pair[1][1]) - f64::from(pair[0][1]);
            dx.hypot(dy) * f64::from(grid.tile_size())
        })
        .sum();
    NavPath {
        points,
        links,
        cost,
        length,
        goal,
        partial,
        revision: grid.revision(),
    }
}

/// Octile movement cost in the same 1000/1414 units used by ordinary steps.
fn octile_distance(from: [i32; 2], to: [i32; 2]) -> u64 {
    let across = u64::from(from[0].abs_diff(to[0]));
    let along = u64::from(from[1].abs_diff(to[1]));
    across.max(along) * 1000 + across.min(along) * 414
}

/// Exact lowest cost-to-distance ratio across ground movement and usable links.
#[derive(Clone, Copy)]
struct StepRatio {
    cost: u64,
    distance: u64,
}

impl StepRatio {
    fn is_less_than(self, other: Self) -> bool {
        u128::from(self.cost) * u128::from(other.distance)
            < u128::from(other.cost) * u128::from(self.distance)
    }
}

/// Lowest exact cost per octile distance among ground movement and usable links.
fn lowest_step_factor(grid: &NavGrid, profile: &NavProfile) -> StepRatio {
    let mut weakest = StepRatio {
        cost: u64::from(profile.area_costs.iter().copied().min().unwrap_or(0)),
        distance: 1,
    };
    for link in grid
        .links()
        .iter()
        .filter(|link| link_usable(grid, link, profile))
    {
        let distance = octile_distance(link.from, link.to);
        if distance == 0 {
            continue;
        }
        let candidate = StepRatio {
            cost: link.cost,
            distance,
        };
        if candidate.is_less_than(weakest) {
            weakest = candidate;
        }
    }
    weakest
}

/// A lower bound on cost to the nearest goal, rounded down after applying the exact movement ratio.
fn estimate(factor: StepRatio, goals: &[[i32; 2]], point: [i32; 2]) -> u64 {
    goals
        .iter()
        .map(|goal| {
            let estimate = u128::from(octile_distance(point, *goal)) * u128::from(factor.cost)
                / u128::from(factor.distance);
            u64::try_from(estimate).unwrap_or(u64::MAX)
        })
        .min()
        .unwrap_or(0)
}

fn partial_is_better(
    point: [i32; 2],
    best: [i32; 2],
    cost: u64,
    best_cost: u64,
    goals: &[[i32; 2]],
    grid: &NavGrid,
) -> bool {
    (nearness(point, goals), cost, grid.index(point))
        < (nearness(best, goals), best_cost, grid.index(best))
}

/// Estimated total cost, cost so far, tile index and tile, cheapest first.
type Queued = Reverse<(u64, u64, usize, [i32; 2])>;

/// Working state of one search.
struct Walk<'a> {
    grid: &'a NavGrid,
    query: &'a NavQuery,
    factor: StepRatio,
    distances: BTreeMap<[i32; 2], u64>,
    previous: BTreeMap<[i32; 2], Arrival>,
    queue: BinaryHeap<Queued>,
    /// The expanded tile where a partial path would end.
    best: [i32; 2],
}

impl<'a> Walk<'a> {
    fn new(grid: &'a NavGrid, query: &'a NavQuery) -> Self {
        let mut walk = Self {
            grid,
            query,
            factor: lowest_step_factor(grid, &query.profile),
            distances: BTreeMap::new(),
            previous: BTreeMap::new(),
            queue: BinaryHeap::new(),
            best: query.start,
        };
        walk.enter(query.start, 0);
        walk
    }

    /// Records the cheapest known cost to a tile and queues it.
    fn enter(&mut self, point: [i32; 2], cost: u64) {
        self.distances.insert(point, cost);
        self.queue.push(Reverse((
            cost.saturating_add(estimate(self.factor, &self.query.goals, point)),
            cost,
            self.grid.index(point).unwrap_or(usize::MAX),
            point,
        )));
    }

    /// The next tile to expand and its cost. Skips queue entries that a cheaper way has replaced.
    fn pop(&mut self) -> Option<([i32; 2], u64)> {
        while let Some(Reverse((_, cost, _, point))) = self.queue.pop() {
            if self.distances.get(&point) == Some(&cost) {
                return Some((point, cost));
            }
        }
        None
    }

    fn expand(&mut self, point: [i32; 2], cost: u64) {
        let best_cost = self.distances[&self.best];
        if partial_is_better(
            point,
            self.best,
            cost,
            best_cost,
            &self.query.goals,
            self.grid,
        ) {
            self.best = point;
        }
        for (next, step, link) in
            neighbours(self.grid, point, &self.query.profile, self.query.circle)
        {
            let Some(next_cost) = cost.checked_add(step) else {
                continue;
            };
            if self.distances.get(&next).is_none_or(|old| next_cost < *old) {
                self.previous.insert(next, Arrival { from: point, link });
                self.enter(next, next_cost);
            }
        }
    }

    fn path(&self, end: [i32; 2], partial: bool) -> NavPath {
        build_path(
            self.grid,
            &self.previous,
            self.query,
            end,
            self.distances[&end],
            partial,
        )
    }
}

/// Finds the cheapest reachable goal. Partial searches return the reachable tile nearest a goal.
pub fn search(grid: &NavGrid, query: &NavQuery) -> Result<SearchResult, NavError> {
    validate(grid, query)?;
    if !query.partial && !reaches_a_goal(grid, query) {
        return Ok(SearchResult {
            path: None,
            status: SearchStatus::Unreachable,
            expanded_nodes: 0,
        });
    }
    let goals: BTreeSet<_> = query.goals.iter().copied().collect();
    let mut walk = Walk::new(grid, query);
    let mut status = SearchStatus::Unreachable;
    let mut expanded_nodes = 0;
    while let Some((point, cost)) = walk.pop() {
        if expanded_nodes >= query.profile.node_budget {
            status = SearchStatus::BudgetExhausted;
            break;
        }
        expanded_nodes += 1;
        if goals.contains(&point) {
            return Ok(SearchResult {
                path: Some(walk.path(point, false)),
                status: SearchStatus::Found,
                expanded_nodes,
            });
        }
        walk.expand(point, cost);
    }
    Ok(SearchResult {
        path: query.partial.then(|| walk.path(walk.best, true)),
        status,
        expanded_nodes,
    })
}

/// Returns all positions reachable within an accumulated movement cost.
pub fn flood(
    grid: &NavGrid,
    start: [i32; 2],
    distance: u64,
    profile: &NavProfile,
) -> Result<Vec<([i32; 2], u64)>, NavError> {
    if grid.index(start).is_none() {
        return Err(NavError::OutsideGrid);
    }
    if !valid_profile(profile) {
        return Err(NavError::InvalidProfile);
    }
    let mut distances = BTreeMap::from([(start, 0u64)]);
    let mut queue = BinaryHeap::from([Reverse((
        0u64,
        grid.index(start).unwrap_or(usize::MAX),
        start,
    ))]);
    while let Some(Reverse((cost, _, point))) = queue.pop() {
        if distances.get(&point) != Some(&cost) {
            continue;
        }
        for (next, step, _) in neighbours(grid, point, profile, None) {
            if let Some(next_cost) = cost
                .checked_add(step)
                .filter(|next_cost| *next_cost <= distance)
                && distances.get(&next).is_none_or(|old| next_cost < *old)
            {
                distances.insert(next, next_cost);
                queue.push(Reverse((
                    next_cost,
                    grid.index(next).unwrap_or(usize::MAX),
                    next,
                )));
            }
        }
    }
    Ok(distances.into_iter().collect())
}
