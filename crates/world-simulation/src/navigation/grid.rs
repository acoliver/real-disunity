use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use super::regions;

/// A non-empty grid-relative rectangle in row-major tile coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// Invalid dimensions, updates, positions, links, profiles or goal lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NavError {
    #[error("invalid grid dimensions, origin, or tile size")]
    InvalidGrid,
    #[error("rectangle or cost count is outside the grid")]
    InvalidUpdate,
    #[error("query needs at least one goal")]
    NoGoals,
    #[error("query position is outside the grid")]
    OutsideGrid,
    #[error("invalid link")]
    InvalidLink,
    #[error("invalid profile or circle")]
    InvalidProfile,
}

/// One-way movement between positions. `kind` selects one bit in a profile mask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavLink {
    pub from: [i32; 2],
    pub to: [i32; 2],
    pub cost: u64,
    pub kind: u8,
    pub owner: u64,
    pub blocked_ends: bool,
}

/// Caller-owned grid with cheap immutable snapshots and copy-on-write cost blocks.
#[derive(Clone)]
pub struct NavGrid {
    tile_size: f32,
    origin: [i32; 2],
    width: usize,
    height: usize,
    blocks: Arc<Vec<Arc<Vec<u8>>>>,
    revision: u64,
    links: Arc<Vec<NavLink>>,
    links_by_start: Arc<BTreeMap<usize, Vec<NavLink>>>,
    /// Sector region labels, shared by snapshots until this grid changes a tile's blocked state.
    regions: Arc<regions::RegionCache>,
}

impl fmt::Debug for NavGrid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NavGrid")
            .field("tile_size", &self.tile_size)
            .field("origin", &self.origin)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("blocks", &self.blocks)
            .field("revision", &self.revision)
            .field("links", &self.links)
            .finish_non_exhaustive()
    }
}

impl NavGrid {
    /// Creates a grid with one byte per tile; zero is blocked and nonzero is an area type.
    pub fn new(
        tile_size: f32,
        origin: [i32; 2],
        width: usize,
        height: usize,
        costs: &[u8],
    ) -> Result<Self, NavError> {
        if width == 0 || height == 0 || !tile_size.is_finite() || tile_size <= 0.0 {
            return Err(NavError::InvalidGrid);
        }
        let len = width.checked_mul(height).ok_or(NavError::InvalidGrid)?;
        let max_x = u32::try_from(width - 1)
            .ok()
            .and_then(|offset| origin[0].checked_add_unsigned(offset));
        let max_y = u32::try_from(height - 1)
            .ok()
            .and_then(|offset| origin[1].checked_add_unsigned(offset));
        if len != costs.len() || max_x.is_none() || max_y.is_none() {
            return Err(NavError::InvalidGrid);
        }
        let blocks = costs
            .chunks(256)
            .map(|chunk| Arc::new(chunk.to_vec()))
            .collect();
        Ok(Self {
            tile_size,
            origin,
            width,
            height,
            blocks: Arc::new(blocks),
            revision: 0,
            links: Arc::new(Vec::new()),
            links_by_start: Arc::new(BTreeMap::new()),
            regions: Arc::new(regions::RegionCache::empty()),
        })
    }

    /// Grid width in tiles.
    pub fn width(&self) -> usize {
        self.width
    }
    /// Grid height in tiles.
    pub fn height(&self) -> usize {
        self.height
    }
    /// Tile edge length in world units.
    pub fn tile_size(&self) -> f32 {
        self.tile_size
    }
    /// Position of tile `[0, 0]`.
    pub fn origin(&self) -> [i32; 2] {
        self.origin
    }
    /// Monotonic revision for tile or link changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Returns a tile's area cost byte, or `None` outside the grid.
    pub fn cost(&self, position: [i32; 2]) -> Option<u8> {
        let index = self.index(position)?;
        self.blocks.get(index / 256)?.get(index % 256).copied()
    }

    /// Maps a valid row-major index to a position; indices beyond the grid clamp to its last tile.
    pub fn position(&self, index: usize) -> [i32; 2] {
        let index = index.min(self.width * self.height - 1);
        let offset = |tiles: usize| u32::try_from(tiles).unwrap_or(u32::MAX);
        [
            self.origin[0].saturating_add_unsigned(offset(index % self.width)),
            self.origin[1].saturating_add_unsigned(offset(index / self.width)),
        ]
    }

    /// Returns the row-major index of an in-grid position.
    pub fn index(&self, position: [i32; 2]) -> Option<usize> {
        let x = usize::try_from(i64::from(position[0]) - i64::from(self.origin[0])).ok()?;
        let y = usize::try_from(i64::from(position[1]) - i64::from(self.origin[1])).ok()?;
        (x < self.width && y < self.height).then(|| y * self.width + x)
    }

    /// Replaces a rectangle's row-major costs and increments the revision once.
    pub fn update(&mut self, rect: NavRect, costs: &[u8]) -> Result<(), NavError> {
        let count = rect
            .width
            .checked_mul(rect.height)
            .ok_or(NavError::InvalidUpdate)?;
        let x_end = rect
            .x
            .checked_add(rect.width)
            .ok_or(NavError::InvalidUpdate)?;
        let y_end = rect
            .y
            .checked_add(rect.height)
            .ok_or(NavError::InvalidUpdate)?;
        if count != costs.len()
            || rect.width == 0
            || rect.height == 0
            || x_end > self.width
            || y_end > self.height
        {
            return Err(NavError::InvalidUpdate);
        }
        let blocks = Arc::make_mut(&mut self.blocks);
        let mut changed_sectors = std::collections::BTreeSet::new();
        for (y, row) in costs.chunks(rect.width).enumerate() {
            let start = (rect.y + y) * self.width + rect.x;
            for (x, cost) in row.iter().enumerate() {
                let index = start + x;
                let tile = &mut Arc::make_mut(&mut blocks[index / 256])[index % 256];
                if (*tile == 0) != (*cost == 0) {
                    changed_sectors.insert(regions::sector_index(
                        self.width,
                        rect.x + x,
                        rect.y + y,
                    ));
                }
                *tile = *cost;
            }
        }
        if !changed_sectors.is_empty() {
            self.regions = Arc::new(self.regions.after_update(changed_sectors));
        }
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Adds one directed link whose endpoints belong to this grid.
    pub fn add_link(&mut self, link: NavLink) -> Result<(), NavError> {
        if link.cost == 0
            || link.kind >= 64
            || self.index(link.from).is_none()
            || self.index(link.to).is_none()
        {
            return Err(NavError::InvalidLink);
        }
        let index = self.index(link.from).ok_or(NavError::InvalidLink)?;
        Arc::make_mut(&mut self.links).push(link.clone());
        Arc::make_mut(&mut self.links_by_start)
            .entry(index)
            .or_default()
            .push(link);
        self.revision = self.revision.saturating_add(1);
        Ok(())
    }

    /// Removes all links owned by `owner` and revises the grid if any were removed.
    pub fn remove_owner(&mut self, owner: u64) {
        let (previous_len, remaining) = {
            let links = Arc::make_mut(&mut self.links);
            let previous_len = links.len();
            links.retain(|link| link.owner != owner);
            (previous_len, links.clone())
        };
        if remaining.len() != previous_len {
            let mut by_start = BTreeMap::new();
            for link in &remaining {
                if let Some(index) = self.index(link.from) {
                    by_start
                        .entry(index)
                        .or_insert_with(Vec::new)
                        .push(link.clone());
                }
            }
            self.links_by_start = Arc::new(by_start);
            self.revision = self.revision.saturating_add(1);
        }
    }

    /// Directed links in insertion order.
    pub fn links(&self) -> &[NavLink] {
        &self.links
    }

    pub(super) fn links_from(&self, point: [i32; 2]) -> &[NavLink] {
        self.index(point)
            .and_then(|index| self.links_by_start.get(&index))
            .map_or(&[], Vec::as_slice)
    }

    /// The connected region of an in-grid tile, or 0 for a blocked one.
    pub(super) fn region_label(&self, position: [i32; 2]) -> Option<u32> {
        Some(self.regions.label(self, self.index(position)?))
    }

    #[cfg(test)]
    pub(super) fn region_labels(&self) -> Vec<u32> {
        (0..self.width * self.height)
            .map(|index| self.regions.label(self, index))
            .collect()
    }

    #[cfg(test)]
    pub(super) fn region_sector_ptrs(&self) -> Vec<Arc<regions::Sector>> {
        self.regions.sector_ptrs(self)
    }

    #[cfg(test)]
    pub(super) fn region_storage_ptr(&self) -> Arc<regions::RegionCache> {
        Arc::clone(&self.regions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn an_oversized_width_is_refused_before_the_origin_can_overflow() {
        assert!(matches!(
            NavGrid::new(1.0, [1, 0], 1usize << 63, 1, &[]),
            Err(NavError::InvalidGrid)
        ));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn an_oversized_height_is_refused_before_the_origin_can_overflow() {
        assert!(matches!(
            NavGrid::new(1.0, [0, i32::MAX], 1, 1usize << 63, &[]),
            Err(NavError::InvalidGrid)
        ));
    }

    #[test]
    fn both_axes_can_end_at_the_last_coordinate_but_cannot_extend_past_it() {
        let max = i32::MAX;
        let grid = NavGrid::new(1.0, [max - 1, max - 1], 2, 2, &[1; 4]).unwrap();
        assert_eq!(grid.position(3), [max, max]);
        for origin in [[max - 1, max], [max, max - 1]] {
            assert!(matches!(
                NavGrid::new(1.0, origin, 2, 2, &[1; 4]),
                Err(NavError::InvalidGrid)
            ));
        }
    }

    #[test]
    fn a_narrow_update_shares_every_untouched_block_with_a_snapshot() {
        let mut grid = NavGrid::new(1.0, [0, 0], 300, 10, &[1; 3000]).unwrap();
        let snapshot = grid.clone();
        let column = NavRect {
            x: 10,
            y: 0,
            width: 1,
            height: 10,
        };
        grid.update(column, &[0; 10]).unwrap();
        let shared: Vec<usize> = (0..grid.blocks.len())
            .filter(|&block| Arc::ptr_eq(&grid.blocks[block], &snapshot.blocks[block]))
            .collect();
        assert_eq!(shared, [6, 11]);
    }
}
