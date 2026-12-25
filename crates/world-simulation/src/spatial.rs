//! Opt-in uniform-grid index over the world positions of active objects.
//!
//! The index never walks the world on its own. Every mutation path the change journal observes
//! also tells the index which objects may have moved, and an object that may have moved leaves
//! the grid until the next refresh. A query combines the grid, which only holds current
//! positions, with a direct evaluation of the few objects waiting for a refresh, so answers are
//! exact at all times. A refresh re-places only those waiting objects.

#[cfg(test)]
mod tests;

use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::HashMap;

use glam::{Mat4, Vec3};

use crate::journal::Change;
use crate::{ObjectHandle, World, WorldError};

/// Waiting objects beyond this count trigger a refresh from the mutation that exceeded it, which
/// bounds the per-query cost of evaluating them directly.
const AUTO_REFRESH: usize = 4096;
/// Widens the cell range of a radius query so f32 rounding in the distance test can never put a
/// matching object outside the cells that are visited. Extra cells only cost time.
const RADIUS_MARGIN: f64 = 1e-6;

/// The grid coordinate of a cell on each axis, stored as the bits of the floored quotient.
type Cell = [u64; 3];

#[derive(Clone, Copy)]
struct Entry {
    handle: ObjectHandle,
    position: Vec3,
}

#[derive(Clone, Copy)]
enum Shape {
    Sphere { center: Vec3, radius: f32 },
    Box { min: Vec3, max: Vec3 },
}

impl Shape {
    fn contains(self, point: Vec3) -> bool {
        match self {
            Self::Sphere { center, radius } => (point - center).length_squared() <= radius * radius,
            Self::Box { min, max } => point.cmpge(min).all() && point.cmple(max).all(),
        }
    }

    /// Conservative axis-aligned bounds of the shape.
    fn bounds(self) -> ([f64; 3], [f64; 3]) {
        match self {
            Self::Sphere { center, radius } => {
                let reach = f64::from(radius) * (1.0 + RADIUS_MARGIN);
                let c = center.to_array().map(f64::from);
                (c.map(|v| v - reach), c.map(|v| v + reach))
            }
            Self::Box { min, max } => {
                (min.to_array().map(f64::from), max.to_array().map(f64::from))
            }
        }
    }
}

#[cfg_attr(test, derive(Clone))]
pub(crate) struct SpatialIndex {
    cell_size: f32,
    cells: HashMap<Cell, Vec<Entry>>,
    placed: FxHashMap<ObjectHandle, (Cell, usize)>,
    parents: FxHashMap<ObjectHandle, ObjectHandle>,
    children: FxHashMap<ObjectHandle, FxHashSet<ObjectHandle>>,
    /// Objects whose indexed position may differ from the grid. None of them is in the grid.
    /// An object here implies its descendants are here too.
    dirty: FxHashSet<ObjectHandle>,
    /// Per-axis range of the cell coordinates that may hold entries, or `None` when the grid is
    /// empty. It grows when an entry is placed and may stay too wide after entries leave; a
    /// refresh that emptied a cell recomputes it exactly.
    occupied: Option<([f64; 3], [f64; 3])>,
    occupied_may_be_wide: bool,
}

impl SpatialIndex {
    fn new(cell_size: f32) -> Self {
        Self {
            cell_size,
            cells: HashMap::new(),
            placed: FxHashMap::default(),
            parents: FxHashMap::default(),
            children: FxHashMap::default(),
            dirty: FxHashSet::default(),
            occupied: None,
            occupied_may_be_wide: false,
        }
    }

    fn axis(&self, value: f64) -> f64 {
        // Adding zero turns -0.0 into 0.0 so equal cells have equal keys.
        (value / f64::from(self.cell_size)).floor() + 0.0
    }

    fn cell_of(&self, point: Vec3) -> Cell {
        point.to_array().map(|v| self.axis(f64::from(v)).to_bits())
    }

    pub(crate) fn observe(&mut self, change: Change) {
        match change {
            Change::Created(object) | Change::Transform(object) | Change::Parent(object) => {
                self.mark(object);
            }
            Change::Destroyed(object) => self.forget(object),
            Change::Properties(_) | Change::Component(..) => {}
        }
    }

    pub(crate) fn mark(&mut self, object: ObjectHandle) {
        let mut pending = vec![object];
        while let Some(next) = pending.pop() {
            if !self.dirty.insert(next) {
                continue;
            }
            self.unplace(next);
            pending.extend(self.children.get(&next).into_iter().flatten().copied());
        }
    }

    fn forget(&mut self, object: ObjectHandle) {
        self.dirty.remove(&object);
        self.unplace(object);
        self.link(object, None);
        self.children.remove(&object);
    }

    fn link(&mut self, object: ObjectHandle, parent: Option<ObjectHandle>) {
        if self.parents.get(&object).copied() == parent {
            return;
        }
        if let Some(old) = self.parents.remove(&object) {
            let emptied = self.children.get_mut(&old).is_some_and(|kids| {
                kids.remove(&object);
                kids.is_empty()
            });
            if emptied {
                self.children.remove(&old);
            }
        }
        if let Some(parent) = parent {
            self.parents.insert(object, parent);
            self.children.entry(parent).or_default().insert(object);
        }
    }

    fn place(&mut self, handle: ObjectHandle, position: Vec3) {
        self.unplace(handle);
        let cell = self.cell_of(position);
        self.occupied = Some(widen(self.occupied, cell));
        let entries = self.cells.entry(cell).or_default();
        self.placed.insert(handle, (cell, entries.len()));
        entries.push(Entry { handle, position });
    }

    fn unplace(&mut self, handle: ObjectHandle) {
        let Some((cell, slot)) = self.placed.remove(&handle) else {
            return;
        };
        let Some(entries) = self.cells.get_mut(&cell) else {
            return;
        };
        entries.swap_remove(slot);
        if let Some(moved) = entries.get(slot)
            && let Some(location) = self.placed.get_mut(&moved.handle)
        {
            location.1 = slot;
        }
        if entries.is_empty() {
            self.cells.remove(&cell);
            self.occupied_may_be_wide = true;
        }
    }

    /// Recomputes the occupied cell range exactly if cells have emptied since the last time.
    fn tighten_occupied(&mut self) {
        if !std::mem::take(&mut self.occupied_may_be_wide) {
            return;
        }
        self.occupied = self
            .cells
            .keys()
            .fold(None, |range, &cell| Some(widen(range, cell)));
    }

    /// Visits entries in the cells touched by the shape's bounds. Returns true if the range
    /// was broader than the occupied grid and we scanned all its entries instead.
    fn visit_candidates(&self, shape: Shape, mut visit: impl FnMut(&Entry)) -> bool {
        let (low, high) = shape.bounds();
        let Some((occupied_low, occupied_high)) = self.occupied else {
            return false;
        };
        // Cells outside the occupied range hold nothing, so clamping keeps the answer exact and
        // keeps an unbounded axis from looking like a span wider than the grid.
        let low: [f64; 3] = std::array::from_fn(|i| self.axis(low[i]).max(occupied_low[i]));
        let high: [f64; 3] = std::array::from_fn(|i| self.axis(high[i]).min(occupied_high[i]));
        if (0..3).any(|i| low[i] > high[i]) {
            return false;
        }
        let span: f64 = (0..3).map(|i| high[i] - low[i] + 1.0).product();
        let occupied = u32::try_from(self.cells.len()).map_or(f64::MAX, f64::from);
        if span > occupied {
            self.cells.values().flatten().for_each(visit);
            return true;
        }
        for x in cell_axis(low[0], high[0]) {
            for y in cell_axis(low[1], high[1]) {
                for z in cell_axis(low[2], high[2]) {
                    let key = [x, y, z].map(f64::to_bits);
                    self.cells
                        .get(&key)
                        .into_iter()
                        .flatten()
                        .for_each(&mut visit);
                }
            }
        }
        false
    }
}

/// The smallest per-axis cell range containing `range` and `cell`.
fn widen(range: Option<([f64; 3], [f64; 3])>, cell: Cell) -> ([f64; 3], [f64; 3]) {
    let coordinates = cell.map(f64::from_bits);
    match range {
        None => (coordinates, coordinates),
        Some((low, high)) => (
            std::array::from_fn(|i| low[i].min(coordinates[i])),
            std::array::from_fn(|i| high[i].max(coordinates[i])),
        ),
    }
}

fn cell_axis(low: f64, high: f64) -> impl Iterator<Item = f64> {
    std::iter::successors(Some(low), move |&cell| {
        // Large finite coordinates can be more than one representable step apart.
        (cell < high).then(|| (cell + 1.0).max(cell.next_up()))
    })
}

fn require_finite(values: &[Vec3]) -> Result<(), WorldError> {
    if values.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(WorldError::InvalidSpatialArgument)
    }
}

impl World {
    /// Starts indexing the world positions of objects that are active in their hierarchy and
    /// published, for [`World::objects_in_radius`], [`World::objects_in_box`] and
    /// [`World::nearest`]. `cell_size` is the grid edge in world units and must be finite and
    /// positive; a size near the typical query radius works best. Costs one pass over the
    /// world now. After that the index follows creation, destruction, transform, parent and
    /// active changes incrementally, so no step rebuilds it.
    ///
    /// Calling it again with the same size does nothing; a different size rebuilds the grid.
    pub fn enable_spatial_index(&mut self, cell_size: f32) -> Result<(), WorldError> {
        if !cell_size.is_finite() || cell_size <= 0.0 {
            return Err(WorldError::InvalidSpatialArgument);
        }
        if self
            .spatial
            .as_ref()
            .is_some_and(|index| index.cell_size.to_bits() == cell_size.to_bits())
        {
            return Ok(());
        }
        let mut index = SpatialIndex::new(cell_size);
        index.dirty.extend(
            self.objects
                .iter(self.identity)
                .map(|(id, _)| ObjectHandle(id)),
        );
        self.spatial = Some(index);
        self.refresh_spatial_index();
        Ok(())
    }

    pub fn has_spatial_index(&self) -> bool {
        self.spatial.is_some()
    }

    /// Moves objects waiting for placement into the grid. Queries are exact without calling
    /// this; it only keeps their cost low. [`World::step_physics`] calls it after each step, and
    /// mutations call it when many objects are waiting.
    pub fn refresh_spatial_index(&mut self) {
        let Some(mut index) = self.spatial.take() else {
            return;
        };
        for object in std::mem::take(&mut index.dirty) {
            match self.live_object(object) {
                Err(_) => index.forget(object),
                Ok(live) => {
                    index.link(object, live.parent);
                    match self.indexed_position(object) {
                        Some(position) => index.place(object, position),
                        None => index.unplace(object),
                    }
                }
            }
        }
        index.tighten_occupied();
        self.spatial = Some(index);
    }

    /// Notes that `object` and its descendants may have moved or changed activity.
    pub(crate) fn spatial_touch(&mut self, object: ObjectHandle) {
        if let Some(index) = &mut self.spatial {
            index.mark(object);
        }
    }

    pub(crate) fn spatial_observe(&mut self, change: Change) {
        let Some(index) = &mut self.spatial else {
            return;
        };
        index.observe(change);
        if index.dirty.len() > AUTO_REFRESH {
            self.refresh_spatial_index();
        }
    }

    /// The world position of `object` when it belongs in the index: live, published, and
    /// active along its whole parent chain, with a finite position.
    fn indexed_position(&self, object: ObjectHandle) -> Option<Vec3> {
        let mut matrix = Mat4::IDENTITY;
        let mut current = Some(object);
        while let Some(handle) = current {
            let live = self.live_object(handle).ok()?;
            if !live.active || self.is_unpublished(handle) {
                return None;
            }
            matrix = self.local_transform(handle).ok()?.matrix() * matrix;
            current = live.parent;
        }
        let position = matrix.w_axis.truncate();
        position.is_finite().then_some(position)
    }

    fn visit_matches(
        &self,
        shape: Shape,
        mut visit: impl FnMut(ObjectHandle, Vec3),
    ) -> Result<bool, WorldError> {
        let index = self
            .spatial
            .as_ref()
            .ok_or(WorldError::SpatialIndexDisabled)?;
        if matches!(shape, Shape::Box { min, max } if min.cmpgt(max).any()) {
            return Ok(false);
        }
        let scanned_all = index.visit_candidates(shape, |entry| {
            #[cfg(test)]
            tests::count_examined(1);
            if shape.contains(entry.position) {
                visit(entry.handle, entry.position);
            }
        });
        // Dirty objects have been removed from their grid cells, so no match is visited twice.
        for &object in &index.dirty {
            #[cfg(test)]
            tests::count_examined(1);
            if let Some(position) = self.indexed_position(object)
                && shape.contains(position)
            {
                visit(object, position);
            }
        }
        Ok(scanned_all)
    }

    fn matching_handles(&self, shape: Shape) -> Result<Vec<ObjectHandle>, WorldError> {
        let mut found = Vec::new();
        self.visit_matches(shape, |handle, _| found.push(handle))?;
        found.sort_unstable();
        Ok(found)
    }

    /// Objects whose world position is within `radius` of `center`, in ascending handle order.
    ///
    /// The distance test is `(position - center).length_squared() <= radius * radius` in f32,
    /// so an object exactly `radius` away is included. A `radius` of zero matches objects at
    /// `center`. Only objects that are live, published and active in their hierarchy are
    /// reported; an object waiting for destruction at the end of the frame is still live.
    ///
    /// Fails with [`WorldError::SpatialIndexDisabled`] before
    /// [`World::enable_spatial_index`], and with [`WorldError::InvalidSpatialArgument`] for a
    /// non-finite `center` or a negative or non-finite `radius`.
    pub fn objects_in_radius(
        &self,
        center: Vec3,
        radius: f32,
    ) -> Result<Vec<ObjectHandle>, WorldError> {
        require_finite(&[center])?;
        if !radius.is_finite() || radius < 0.0 {
            return Err(WorldError::InvalidSpatialArgument);
        }
        self.matching_handles(Shape::Sphere { center, radius })
    }

    /// Objects whose world position lies in the box from `min` to `max`, in ascending handle
    /// order. Both corners are inclusive on every axis. A box with `min` above `max` on any
    /// axis is empty. Reports the same objects as [`World::objects_in_radius`].
    ///
    /// Fails with [`WorldError::SpatialIndexDisabled`] before [`World::enable_spatial_index`],
    /// and with [`WorldError::InvalidSpatialArgument`] for a non-finite corner.
    pub fn objects_in_box(&self, min: Vec3, max: Vec3) -> Result<Vec<ObjectHandle>, WorldError> {
        require_finite(&[min, max])?;
        self.matching_handles(Shape::Box { min, max })
    }

    fn radius_match(
        &self,
        center: Vec3,
        radius: f32,
        filter: &impl Fn(ObjectHandle) -> bool,
    ) -> Result<(Option<(f32, ObjectHandle)>, bool), WorldError> {
        let mut best: Option<(f32, ObjectHandle)> = None;
        let scanned_all = self.visit_matches(Shape::Sphere { center, radius }, |handle, p| {
            if filter(handle) {
                let distance = (p - center).length_squared();
                if best.is_none_or(|(d, h)| distance.total_cmp(&d).then(handle.cmp(&h)).is_lt()) {
                    best = Some((distance, handle));
                }
            }
        })?;
        Ok((best, scanned_all))
    }

    /// The object nearest to `center` among those within `max_radius` (inclusive, tested as in
    /// [`World::objects_in_radius`]) for which `filter` returns true, or `None`. Squared f32
    /// distances that compare equal are ties, and the lower handle wins. Callers exclude a
    /// reference object by filtering it out.
    ///
    /// Fails like [`World::objects_in_radius`].
    pub fn nearest(
        &self,
        center: Vec3,
        max_radius: f32,
        filter: impl Fn(ObjectHandle) -> bool,
    ) -> Result<Option<ObjectHandle>, WorldError> {
        require_finite(&[center])?;
        if !max_radius.is_finite() || max_radius < 0.0 {
            return Err(WorldError::InvalidSpatialArgument);
        }
        let first = self
            .spatial
            .as_ref()
            .map_or(max_radius, |index| index.cell_size);
        // Growing the radius keeps the cost near the distance of the answer. Anything closer
        // than the best match inside the current radius would be inside it too.
        let mut radius = first.min(max_radius);
        loop {
            let (best, scanned_all) = self.radius_match(center, radius, &filter)?;
            if best.is_some() || radius >= max_radius {
                return Ok(best.map(|(_, handle)| handle));
            }
            radius = if scanned_all {
                max_radius
            } else {
                (radius * 2.0).min(max_radius)
            };
        }
    }
}
