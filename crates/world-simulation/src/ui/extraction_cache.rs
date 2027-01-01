//! The canvas order cache also owns default-layout presentation fragments.
mod inputs;
mod output;
mod patch;
mod rows;

use super::contribution::clip::ClipContext;
use super::contribution::{ExtractionRows, UiRenderPlan};
use super::presentation::UiPresentation;
use super::{CanvasGroup, FontBook, UiGraphic, UiLayout};
use crate::presentation::{
    Camera,
    frame::{UiRefreshCauses, UiRefreshCounts},
};
use crate::presentation_revisions::{
    PresentationChanges, PresentationCursor, PresentationKind, PresentationKinds,
};
use crate::{ComponentHandle, ObjectHandle, World, WorldError};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) const ROWS: u8 = 1;
pub(crate) const LAYOUT: u8 = ROWS | 2;
pub(crate) const GROUPS: u8 = ROWS | 4;
pub(crate) const CLIPS: u8 = 8;
pub(crate) const CONTEXT: u8 = GROUPS | LAYOUT | CLIPS;
pub(crate) const TOPOLOGY: u8 = CONTEXT | 16;
/// An input that no rectangle records changed, so no row can be kept.
const EVERY_ROW: u8 = 32;

/// A completed native UI observation. The detached presentation and the legacy inputs share
/// extraction; legacy camera projection and texture allocation are still frame-local.
#[derive(Clone, Debug)]
pub struct PreparedUi {
    pub presentation: Arc<UiPresentation>,
    pub plan: UiRenderPlan,
    pub graphics: Vec<UiGraphic>,
}

#[derive(Clone, Default)]
pub(crate) struct CanvasOrders {
    partitions: BTreeMap<ObjectHandle, Partition>,
    dirty: BTreeMap<ObjectHandle, u8>,
    dirty_causes: BTreeMap<ObjectHandle, CauseSet>,
    /// Objects whose rows alone are stale, per partition; a partition with flags in
    /// `dirty` rebuilds them anyway.
    dirty_objects: BTreeMap<ObjectHandle, BTreeSet<ObjectHandle>>,
    discover: BTreeSet<ObjectHandle>,
    ancestors: Reverse<ObjectHandle>,
    cameras: Reverse<ComponentHandle>,
    dimensions: [u32; 2],
    font_book: u64,
    mask: u32,
    cursor: PresentationCursor,
    snapshot: Option<Arc<PreparedUi>>,
}
#[derive(Clone, Copy, Default)]
struct CauseSet(u8);

impl CauseSet {
    fn insert(&mut self, cause: Cause) {
        self.0 |= 1 << cause as u8;
    }

    fn add_counts(self, counts: &mut UiRefreshCauses) {
        counts.hierarchy += u64::from(self.0 & (1 << Cause::Hierarchy as u8) != 0);
        counts.activity += u64::from(self.0 & (1 << Cause::Activity as u8) != 0);
        counts.enabled += u64::from(self.0 & (1 << Cause::Enabled as u8) != 0);
        counts.rect += u64::from(self.0 & (1 << Cause::Rect as u8) != 0);
        counts.transform += u64::from(self.0 & (1 << Cause::Transform as u8) != 0);
        counts.render += u64::from(self.0 & (1 << Cause::Render as u8) != 0);
        counts.frame_inputs += u64::from(self.0 & (1 << Cause::FrameInputs as u8) != 0);
        counts.discovery += u64::from(self.0 & (1 << Cause::Discovery as u8) != 0);
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Cause {
    Hierarchy,
    Activity,
    Enabled,
    Rect,
    Transform,
    Render,
    FrameInputs,
    Discovery,
}

impl From<PresentationKind> for Cause {
    fn from(kind: PresentationKind) -> Self {
        match kind {
            PresentationKind::Hierarchy => Self::Hierarchy,
            PresentationKind::Activity => Self::Activity,
            PresentationKind::Enabled => Self::Enabled,
            PresentationKind::Rect => Self::Rect,
            PresentationKind::Transform => Self::Transform,
            PresentationKind::Render => Self::Render,
        }
    }
}

type Reverse<K> = BTreeMap<K, BTreeSet<ObjectHandle>>;

#[derive(Clone, Default)]
struct Partition {
    path: Vec<ObjectHandle>,
    nodes: Vec<ObjectHandle>,
    preorder: BTreeMap<ObjectHandle, i32>,
    dependencies: Dependencies,
    clips: Option<ClipContext>,
    groups: BTreeMap<ObjectHandle, CanvasGroup>,
    layout: Option<Result<UiLayout, WorldError>>,
    rows: ExtractionRows,
    uses_mask: bool,
    legacy_order: bool,
}

#[derive(Clone, Default)]
struct Dependencies {
    ancestors: BTreeSet<ObjectHandle>,
    cameras: BTreeSet<ComponentHandle>,
}

/// Timings for the work performed by one partition refresh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RefreshTimes {
    pub(crate) remove_dependencies: Duration,
    pub(crate) add_dependencies: Duration,
    pub(crate) owned_components: Duration,
    pub(crate) ancestry: Duration,
    pub(crate) refresh_clips: Duration,
    pub(crate) uses_mask: Duration,
    pub(crate) drop_previous_layout: Duration,
    pub(crate) layout_inputs: Duration,
    pub(crate) layout_resolve: Duration,
    pub(crate) layout_rectangles: Duration,
    pub(crate) layout_sort: Duration,
    pub(crate) layout_dependencies: Duration,
    pub(crate) layout: Duration,
    pub(crate) counting: Duration,
    pub(crate) rows: Duration,
}

/// The time one prepare spends in each phase, for the profile record.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PrepareTimes {
    pub(crate) sync: Duration,
    pub(crate) refresh: Duration,
    /// Parts of `refresh`.
    pub(crate) parts: RefreshTimes,
    pub(crate) counts: UiRefreshCounts,
    pub(crate) assemble: Duration,
    pub(crate) canvas_count: usize,
    pub(crate) draw_count: usize,
    pub(crate) changed: Vec<CanvasRefresh>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanvasRefresh {
    pub root: ObjectHandle,
    pub kind: &'static str,
    pub flags: u8,
    pub changed_objects: usize,
    pub draws: usize,
    pub nodes: usize,
}

/// An unprofiled prepare reads no clock.
pub(super) fn timed<T>(phase: Option<&mut Duration>, work: impl FnOnce() -> T) -> T {
    let Some(phase) = phase else { return work() };
    let started = Instant::now();
    let result = work();
    *phase += started.elapsed();
    result
}

impl CanvasOrders {
    pub(crate) fn prepare(
        &mut self,
        world: &World,
        mut times: Option<&mut PrepareTimes>,
        fonts: &FontBook,
        viewport: [u32; 2],
        camera: Option<&Camera>,
    ) -> Result<Arc<PreparedUi>, WorldError> {
        super::layout::check_viewport(viewport.into())?;
        timed(times.as_mut().map(|t| &mut t.sync), || {
            self.sync_changes(world);
        });
        self.discover(world)?;
        self.note_frame_inputs(fonts, viewport, camera);
        if self.dirty.is_empty()
            && self.dirty_objects.is_empty()
            && let Some(snapshot) = &self.snapshot
        {
            if let Some(times) = times.as_deref_mut() {
                self.count_canvases(times);
            }
            return Ok(snapshot.clone());
        }
        self.snapshot = None;
        let frame = inputs::RefreshInputs {
            world,
            fonts,
            viewport,
            camera,
        };
        let (refresh, counts, parts, changed) = match times.as_deref_mut() {
            Some(t) => (
                Some(&mut t.refresh),
                Some(&mut t.counts),
                Some(&mut t.parts),
                Some(&mut t.changed),
            ),
            None => (None, None, None, None),
        };
        timed(refresh, || {
            self.refresh_dirty(&frame, counts, parts, changed)
        })?;
        if let Some(times) = times.as_deref_mut() {
            times.refresh = times.refresh.saturating_sub(times.parts.counting);
        }
        if let Some(times) = times.as_deref_mut() {
            self.count_canvases(times);
        }
        let snapshot = Arc::new(timed(times.map(|t| &mut t.assemble), || {
            output::assemble(&self.partitions, viewport, fonts.limits())
        })?);
        self.snapshot = Some(snapshot.clone());
        Ok(snapshot)
    }

    fn count_canvases(&self, times: &mut PrepareTimes) {
        times.canvas_count = self.partitions.len();
        times.draw_count = self
            .partitions
            .values()
            .map(|partition| partition.rows.graphics.len())
            .sum();
    }

    fn sync_changes(&mut self, world: &World) {
        match world.changes_since(self.cursor, PresentationKinds::ALL) {
            PresentationChanges::FullResync { cursor } => {
                self.cursor = cursor;
                for root in self.partitions.keys().copied().collect::<Vec<_>>() {
                    self.mark_cause(root, TOPOLOGY, Cause::Discovery);
                }
                self.discover.extend(world.ui_partition_handles());
            }
            PresentationChanges::Changes { cursor, changes } => {
                self.cursor = cursor;
                for change in changes {
                    self.apply_change(world, &change);
                }
            }
        }
    }

    fn apply_change(
        &mut self,
        world: &World,
        change: &crate::presentation_revisions::PresentationChange,
    ) {
        let flags = change_flags(world, change);
        let patch_root = (change.kind == PresentationKind::Render && !change.deleted)
            .then(|| self.patchable_root(world, change.object, change.revision))
            .flatten();
        let old_roots = self
            .ancestors
            .get(&change.object)
            .cloned()
            .unwrap_or_default();
        for root in old_roots {
            self.mark_render(root, flags, change.object, patch_root, change.kind.into());
        }
        if !world.object_alive(change.object) {
            self.partitions.remove(&change.object);
            self.dirty.remove(&change.object);
            self.dirty_causes.remove(&change.object);
            self.dirty_objects.remove(&change.object);
        } else if let Some(root) = world.ui_partition_key(change.object) {
            self.mark_render(root, flags, change.object, patch_root, change.kind.into());
        }
        if change.kind == PresentationKind::Hierarchy || change.deleted {
            self.discover.insert(change.object);
        }
    }

    fn note_frame_inputs(&mut self, fonts: &FontBook, viewport: [u32; 2], camera: Option<&Camera>) {
        let mask = camera.map_or(u32::MAX, |camera| camera.culling_mask);
        if self.dimensions == viewport && self.font_book == fonts.identity() && self.mask == mask {
            return;
        }
        // The snapshot's layout carries the old viewport and limits even when no partition is
        // dirtied (no canvas, or none using the mask), so it cannot be reused.
        self.snapshot = None;
        let affected: Vec<_> = self
            .partitions
            .iter()
            .filter_map(|(&root, partition)| {
                let flags = if self.dimensions != viewport {
                    LAYOUT | EVERY_ROW
                } else if self.font_book != fonts.identity()
                    || (self.mask != mask && partition.uses_mask)
                {
                    ROWS | EVERY_ROW
                } else {
                    return None;
                };
                Some((root, flags))
            })
            .collect();
        for (root, flags) in affected {
            self.mark_cause(root, flags, Cause::FrameInputs);
        }
        self.dimensions = viewport;
        self.font_book = fonts.identity();
        self.mask = mask;
    }

    fn refresh(
        &mut self,
        inputs: &inputs::RefreshInputs<'_>,
        root: ObjectHandle,
        edited: &BTreeSet<ObjectHandle>,
        mut parts: Option<&mut RefreshTimes>,
    ) -> Result<(), WorldError> {
        let flags = self.dirty.remove(&root).unwrap_or_default();
        let mut partition = self.partitions.remove(&root).unwrap_or_default();
        let remove_dependencies = parts
            .as_deref_mut()
            .map(|parts| &mut parts.remove_dependencies);
        timed(remove_dependencies, || {
            self.remove_dependencies(root, &partition.dependencies)
        });
        if !inputs.world.ui_is_partition(root) {
            return Ok(());
        }
        let result = partition.refresh(inputs, root, flags, edited, parts.as_deref_mut());
        let add_dependencies = parts
            .as_deref_mut()
            .map(|parts| &mut parts.add_dependencies);
        timed(add_dependencies, || {
            self.add_dependencies(root, &partition.dependencies)
        });
        self.partitions.insert(root, partition);
        if result.is_err() {
            // The edited objects are not kept, so the retry rebuilds what they affect.
            self.mark(root, flags | CLIPS | EVERY_ROW);
        }
        result
    }

    pub(super) fn depths(
        &mut self,
        world: &World,
        root: ObjectHandle,
        nearest: ObjectHandle,
        object: ObjectHandle,
    ) -> Result<(i32, i32), WorldError> {
        self.sync_changes(world);
        self.discover(world)?;
        // A pending standalone canvas is ignored by click depth. Its nested canvas may be
        // a click root even though the published draw walk still sees the outer canvas.
        if world.ui_partition_key(root) != Some(root) {
            let order = raw_order(&world.subtree(root)?);
            return Ok(relative(&order, object, nearest));
        }
        let partition = self.partitions.entry(root).or_default();
        let flags = self.dirty.get(&root).copied().unwrap_or_default();
        if partition.nodes.is_empty() || flags & 16 != 0 {
            partition.build_topology(world, root)?;
            self.dirty.insert(root, (flags & !16) | CONTEXT);
        }
        Ok(relative(&partition.preorder, object, nearest))
    }

    fn mark(&mut self, root: ObjectHandle, flags: u8) {
        *self.dirty.entry(root).or_default() |= flags;
    }

    pub(super) fn mark_cause(&mut self, root: ObjectHandle, flags: u8, cause: Cause) {
        self.mark(root, flags);
        self.dirty_causes.entry(root).or_default().insert(cause);
    }
}

fn change_flags(world: &World, change: &crate::presentation_revisions::PresentationChange) -> u8 {
    match change.kind {
        PresentationKind::Hierarchy => TOPOLOGY,
        PresentationKind::Activity | PresentationKind::Enabled => CONTEXT,
        PresentationKind::Rect if world.ui_has_canvas(change.object) => TOPOLOGY,
        // Text without a rectangle depends on whether its canvas's camera still exists.
        PresentationKind::Rect if change.deleted => LAYOUT | EVERY_ROW,
        PresentationKind::Rect | PresentationKind::Transform => LAYOUT,
        PresentationKind::Render if change.deleted => CONTEXT,
        PresentationKind::Render => GROUPS | ROWS | CLIPS,
    }
}

fn raw_order(nodes: &[ObjectHandle]) -> BTreeMap<ObjectHandle, i32> {
    nodes.iter().copied().zip(0..).collect()
}

fn relative(
    order: &BTreeMap<ObjectHandle, i32>,
    object: ObjectHandle,
    nearest: ObjectHandle,
) -> (i32, i32) {
    (order[&object], order[&object] - order[&nearest])
}

impl World {
    pub(crate) fn with_ui_orders<T>(
        &mut self,
        run: impl FnOnce(&Self, &mut CanvasOrders) -> T,
    ) -> T {
        let mut orders = std::mem::take(&mut self.ui_canvas_orders);
        let result = run(self, &mut orders);
        self.ui_canvas_orders = orders;
        result
    }
}

#[cfg(test)]
mod refresh_tests;
