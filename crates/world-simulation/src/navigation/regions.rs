use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use super::grid::NavGrid;
use super::search::{NavQuery, link_usable, steps};

const SIDE: usize = 64;
const BLOCKED: u32 = 0;

pub(super) struct Sector {
    labels: Vec<u16>,
    count: u16,
}

/// Pairs of labels that touch across a sector's right and lower edge.
#[derive(Default)]
struct Edges {
    right: Vec<(u16, u16)>,
    below: Vec<(u16, u16)>,
}

struct RegionMap {
    across: usize,
    sectors: Vec<Arc<Sector>>,
    edges: Vec<Arc<Edges>>,
    /// Each sector's first entry in `roots`.
    first: Vec<u32>,
    /// The joined region of every sector label.
    roots: Vec<u32>,
}

/// The sector that holds a tile.
pub(super) fn sector_index(width: usize, x: usize, y: usize) -> usize {
    y / SIDE * width.div_ceil(SIDE) + x / SIDE
}

pub(super) struct RegionCache {
    base: Option<Arc<RegionMap>>,
    changed: BTreeSet<usize>,
    built: OnceLock<Arc<RegionMap>>,
}

impl RegionCache {
    pub(super) fn empty() -> Self {
        Self {
            base: None,
            changed: BTreeSet::new(),
            built: OnceLock::new(),
        }
    }

    pub(super) fn after_update(&self, additional: BTreeSet<usize>) -> Self {
        let (base, mut changed) = match self.built.get() {
            Some(base) => (Some(Arc::clone(base)), BTreeSet::new()),
            None => (self.base.clone(), self.changed.clone()),
        };
        changed.extend(additional);
        Self {
            base,
            changed,
            built: OnceLock::new(),
        }
    }

    fn map(&self, grid: &NavGrid) -> &RegionMap {
        self.built.get_or_init(|| {
            Arc::new(match &self.base {
                Some(base) => base.relabel(grid, &self.changed),
                None => RegionMap::from_grid(grid),
            })
        })
    }

    /// The region of the tile at a row-major index, or `BLOCKED`.
    pub(super) fn label(&self, grid: &NavGrid, index: usize) -> u32 {
        self.map(grid)
            .label(index % grid.width(), index / grid.width())
    }

    #[cfg(test)]
    pub(super) fn sector_ptrs(&self, grid: &NavGrid) -> Vec<Arc<Sector>> {
        self.map(grid).sectors.clone()
    }
}

impl RegionMap {
    fn from_grid(grid: &NavGrid) -> Self {
        let across = grid.width().div_ceil(SIDE);
        let down = grid.height().div_ceil(SIDE);
        let sectors = (0..across * down)
            .map(|index| Arc::new(label_sector(grid, index % across, index / across)))
            .collect();
        let mut map = Self {
            across,
            sectors,
            edges: vec![Arc::default(); across * down],
            first: Vec::new(),
            roots: Vec::new(),
        };
        for index in 0..map.sectors.len() {
            map.recache_edges(index);
        }
        map.join();
        map
    }

    fn relabel(&self, grid: &NavGrid, changed: &BTreeSet<usize>) -> Self {
        let mut map = Self {
            across: self.across,
            sectors: self.sectors.clone(),
            edges: self.edges.clone(),
            first: Vec::new(),
            roots: Vec::new(),
        };
        for &index in changed {
            map.sectors[index] =
                Arc::new(label_sector(grid, index % map.across, index / map.across));
        }
        let mut edges = BTreeSet::new();
        for &index in changed {
            edges.insert(index);
            if index % map.across > 0 {
                edges.insert(index - 1);
            }
            if index >= map.across {
                edges.insert(index - map.across);
            }
        }
        for index in edges {
            map.recache_edges(index);
        }
        map.join();
        map
    }

    fn recache_edges(&mut self, index: usize) {
        let mut edges = Edges::default();
        if index % self.across + 1 < self.across {
            for y in 0..SIDE {
                let pair = (
                    self.sectors[index].labels[y * SIDE + SIDE - 1],
                    self.sectors[index + 1].labels[y * SIDE],
                );
                if pair.0 != 0 && pair.1 != 0 && edges.right.last() != Some(&pair) {
                    edges.right.push(pair);
                }
            }
        }
        if index + self.across < self.sectors.len() {
            for x in 0..SIDE {
                let pair = (
                    self.sectors[index].labels[(SIDE - 1) * SIDE + x],
                    self.sectors[index + self.across].labels[x],
                );
                if pair.0 != 0 && pair.1 != 0 && edges.below.last() != Some(&pair) {
                    edges.below.push(pair);
                }
            }
        }
        self.edges[index] = Arc::new(edges);
    }

    fn join(&mut self) {
        self.first.clear();
        let mut total = 0u32;
        for sector in &self.sectors {
            self.first.push(total);
            total += u32::from(sector.count);
        }
        let mut roots: Vec<u32> = (0..total).collect();
        for index in 0..self.sectors.len() {
            for &(left, right) in &self.edges[index].right {
                let a = find(&mut roots, self.first[index] + u32::from(left) - 1);
                let b = find(&mut roots, self.first[index + 1] + u32::from(right) - 1);
                roots[a.max(b) as usize] = a.min(b);
            }
            for &(top, bottom) in &self.edges[index].below {
                let a = find(&mut roots, self.first[index] + u32::from(top) - 1);
                let b = find(
                    &mut roots,
                    self.first[index + self.across] + u32::from(bottom) - 1,
                );
                roots[a.max(b) as usize] = a.min(b);
            }
        }
        for node in 0..total {
            roots[node as usize] = find(&mut roots, node);
        }
        self.roots = roots;
    }

    fn label(&self, x: usize, y: usize) -> u32 {
        let index = y / SIDE * self.across + x / SIDE;
        match self.sectors[index].labels[y % SIDE * SIDE + x % SIDE] {
            0 => BLOCKED,
            local => self.roots[(self.first[index] + u32::from(local) - 1) as usize] + 1,
        }
    }
}

fn find(roots: &mut [u32], mut node: u32) -> u32 {
    while roots[node as usize] != node {
        roots[node as usize] = roots[roots[node as usize] as usize];
        node = roots[node as usize];
    }
    node
}

/// Labels the open tiles of one sector, joining only tiles inside it. Tiles past the grid's edge stay blocked.
fn label_sector(grid: &NavGrid, sx: usize, sy: usize) -> Sector {
    let (x0, y0) = (sx * SIDE, sy * SIDE);
    let mut open = vec![false; SIDE * SIDE];
    for y in 0..SIDE.min(grid.height() - y0) {
        for x in 0..SIDE.min(grid.width() - x0) {
            let tile = grid.position((y0 + y) * grid.width() + x0 + x);
            open[y * SIDE + x] = grid.cost(tile).is_some_and(|cost| cost > 0);
        }
    }
    let mut labels = vec![0; SIDE * SIDE];
    let mut count = 0;
    for start in 0..open.len() {
        if open[start] && labels[start] == 0 {
            count += 1;
            fill(&open, &mut labels, start, count);
        }
    }
    Sector { labels, count }
}

fn fill(open: &[bool], labels: &mut [u16], start: usize, label: u16) {
    labels[start] = label;
    let mut pending = vec![start];
    while let Some(at) = pending.pop() {
        let (x, y) = (at % SIDE, at / SIDE);
        for (inside, next) in [
            (x > 0, at.wrapping_sub(1)),
            (x + 1 < SIDE, at + 1),
            (y > 0, at.wrapping_sub(SIDE)),
            (y + 1 < SIDE, at + SIDE),
        ] {
            if inside && open[next] && labels[next] == 0 {
                labels[next] = label;
                pending.push(next);
            }
        }
    }
}

struct Reached<'a> {
    grid: &'a NavGrid,
    regions: BTreeSet<u32>,
    blocked: BTreeSet<[i32; 2]>,
}
impl Reached<'_> {
    fn region(&self, point: [i32; 2]) -> Option<u32> {
        let label = self.grid.region_label(point)?;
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

pub(super) fn reaches_a_goal(grid: &NavGrid, query: &NavQuery) -> bool {
    let mut reached = Reached {
        grid,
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
