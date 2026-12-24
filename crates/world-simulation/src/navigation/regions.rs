use std::collections::BTreeSet;

use super::grid::NavGrid;
use super::search::{NavQuery, link_usable, steps};

/// Label of a blocked tile, which belongs to no region.
const BLOCKED: u32 = 0;

/// Labels each open tile with its region: the tiles joined to it by ordinary steps. Links are not part of the labels.
pub(super) fn label(grid: &NavGrid) -> Vec<u32> {
    let count = grid.width() * grid.height();
    let mut labels = vec![BLOCKED; count];
    let mut region = BLOCKED;
    let mut pending = Vec::new();
    for index in 0..count {
        let start = grid.position(index);
        if labels[index] != BLOCKED || grid.cost(start).is_none_or(|cost| cost == 0) {
            continue;
        }
        region += 1;
        labels[index] = region;
        pending.push(start);
        while let Some(point) = pending.pop() {
            for (next, _) in steps(grid, point) {
                if let Some(next_index) = grid.index(next).filter(|next| labels[*next] == BLOCKED) {
                    labels[next_index] = region;
                    pending.push(next);
                }
            }
        }
    }
    labels
}

struct Reached<'a> {
    grid: &'a NavGrid,
    labels: &'a [u32],
    regions: BTreeSet<u32>,
    /// Blocked tiles stood on: the start, or the end of a link that works there.
    blocked: BTreeSet<[i32; 2]>,
}

impl Reached<'_> {
    fn region(&self, point: [i32; 2]) -> Option<u32> {
        let label = self.labels[self.grid.index(point)?];
        (label != BLOCKED).then_some(label)
    }

    fn contains(&self, point: [i32; 2]) -> bool {
        self.region(point).map_or_else(
            || self.blocked.contains(&point),
            |region| self.regions.contains(&region),
        )
    }

    fn enter(&mut self, point: [i32; 2]) {
        if let Some(region) = self.region(point) {
            self.regions.insert(region);
        } else if self.blocked.insert(point) {
            for (next, _) in steps(self.grid, point) {
                self.regions.extend(self.region(next));
            }
        }
    }
}

/// Whether steps and allowed links lead from the start to any goal. Ignores the query's circle, so it may accept a goal
/// that only the circle cuts off, but it never refuses a reachable one.
pub(super) fn reaches_a_goal(grid: &NavGrid, query: &NavQuery) -> bool {
    let mut reached = Reached {
        grid,
        labels: grid.region_labels(),
        regions: BTreeSet::new(),
        blocked: BTreeSet::new(),
    };
    reached.enter(query.start);
    let mut unused: Vec<_> = grid
        .links()
        .iter()
        .filter(|link| link_usable(grid, link, &query.profile))
        .collect();
    loop {
        let before = unused.len();
        unused.retain(|link| {
            let usable = reached.contains(link.from);
            if usable {
                reached.enter(link.to);
            }
            !usable
        });
        if unused.len() == before {
            break;
        }
    }
    query.goals.iter().any(|goal| reached.contains(*goal))
}
