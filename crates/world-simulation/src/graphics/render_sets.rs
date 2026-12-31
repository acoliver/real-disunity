//! The renderers a camera render or a culling draws, fixed when the script calls it.
//!
//! `Camera.Render` draws at once, so a script may switch an object on for the call and off again
//! after it, as a bake into a render texture does. The frame's snapshot is taken when the frame
//! ends, when that object is inactive again. The world therefore records, for each camera render,
//! which renderers were drawable at the call, and the snapshot lists exactly those renderers. A
//! renderer that is drawable when the snapshot is taken but was not when a record was made is in no
//! set, so no record draws it.
//!
//! A set holds drawable renderers that
//! sit on an object active in the hierarchy, on a layer the camera's culling mask admits. Consecutive records
//! of one mask share a set while nothing that decides drawability changes; `drawable_epoch` counts
//! those changes.
//!
//! Changes that follow from one already noted need no note of their own. A renderer's removal
//! retires its components first, which note it, so removing the object notes nothing more, and a
//! rolled back edit undoes a change that noted itself when it was made, with no record between.

use std::collections::{BTreeMap, BTreeSet};

use rustc_hash::FxHashMap;

use super::{GraphicsMeasurements, OffscreenWork, SharedSection};
use crate::presentation_revisions::{
    PresentationChanges, PresentationCursor, PresentationKind, PresentationKinds,
};
#[cfg(feature = "ui")]
use crate::ui::{
    CanvasMode,
    world_graphics::{WorldGraphics, alpha, has_triangles},
};
use crate::{
    ComponentDesc, ComponentHandle, ComponentSnapshot, MeshFilter, MeshRenderer, ObjectHandle,
    RendererKind, World,
};

/// What a component contributes to a renderer being drawable. A component that contributes
/// nothing is not any set's concern, whether it is absent or only present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawInput {
    /// A mesh renderer of the mesh kind that is enabled and not forced off.
    ShownRenderer,
    /// A skinned mesh renderer that is enabled, not forced off and names a drawn mesh.
    ShownOwnMesh,
    ShownSprite,
    /// A mesh filter that has a drawn mesh. Which mesh it is does not matter to a set: the mesh
    /// is read when the snapshot is taken.
    MeshedFilter,
    #[cfg(feature = "ui")]
    Canvas {
        world_space: bool,
        enabled: bool,
    },
    #[cfg(feature = "ui")]
    CanvasGroup {
        alpha_bits: u32,
        ignores_parent: bool,
    },
    #[cfg(feature = "ui")]
    ShownCanvasRenderer,
    #[cfg(feature = "ui")]
    RectTransform,
}

impl ComponentDesc {
    #[cfg(feature = "ui")]
    pub(crate) fn affects_canvas_membership(&self) -> bool {
        matches!(
            self.draw_input(),
            Some(
                DrawInput::Canvas { .. }
                    | DrawInput::CanvasGroup { .. }
                    | DrawInput::RectTransform
                    | DrawInput::ShownCanvasRenderer
            )
        )
    }

    /// What this component contributes to deciding which renderers draw, or `None` when it
    /// contributes nothing: a mesh renderer that is enabled and not forced off, a skinned one
    /// only when it names a drawn mesh, or a mesh filter that has a drawn mesh. A component that
    /// contributes nothing is no set's concern, whether it is absent or only present.
    pub(crate) fn draw_input(&self) -> Option<DrawInput> {
        match self {
            Self::MeshRenderer(renderer) if !renderer.shows() => None,
            Self::MeshRenderer(renderer) => match renderer.kind {
                RendererKind::Mesh => Some(DrawInput::ShownRenderer),
                RendererKind::Skinned | RendererKind::Particle => {
                    renderer.own_mesh().map(|_| DrawInput::ShownOwnMesh)
                }
            },
            Self::Sprite(renderer) if renderer.shows_in_lists() => Some(DrawInput::ShownSprite),
            Self::MeshFilter(filter) => filter_draws(filter).map(|_| DrawInput::MeshedFilter),
            #[cfg(feature = "ui")]
            Self::RectTransform(_) => Some(DrawInput::RectTransform),
            #[cfg(feature = "ui")]
            Self::Canvas(canvas) => Some(DrawInput::Canvas {
                world_space: canvas.mode == CanvasMode::WorldSpace,
                enabled: canvas.enabled,
            }),
            #[cfg(feature = "ui")]
            Self::CanvasGroup(group) if group.enabled => Some(DrawInput::CanvasGroup {
                alpha_bits: group.alpha.to_bits(),
                ignores_parent: group.flags.ignore_parent_groups,
            }),
            #[cfg(feature = "ui")]
            Self::CanvasRenderer(renderer)
                if !renderer.flags.cull && has_triangles(renderer) && alpha(renderer) > 0. =>
            {
                Some(DrawInput::ShownCanvasRenderer)
            }
            _ => None,
        }
    }
}

/// The 32 bit index of the `count`th record, set or renderer of a frame's snapshot. A frame holds
/// fewer than [`MAX_OFFSCREEN_WORK`](super::MAX_OFFSCREEN_WORK) records, which `push_offscreen`
/// enforces before it numbers one, and no more sets than records. A snapshot lists a renderer at
/// most once, and the world holds at most `max_components` components, a `u32`.
pub(super) fn index_of(count: usize) -> Result<u32, crate::WorldError> {
    u32::try_from(count)
        .map_err(|_| crate::WorldError::CapacityExceeded(crate::LimitKind::Graphics))
}

/// The mesh a mesh filter draws, or `None` when it has none. Which mesh it is does not matter to
/// a set, which holds renderers: the mesh is read when the snapshot is taken.
fn filter_draws(filter: &MeshFilter) -> Option<u64> {
    (filter.drawn_mesh != 0).then_some(filter.drawn_mesh)
}

#[derive(Clone, Copy)]
struct Candidate {
    owner: ObjectHandle,
    handle: ComponentHandle,
    layer: u8,
    kind: CandidateKind,
}

#[derive(Clone, Copy)]
enum CandidateKind {
    Mesh,
    Sprite,
    #[cfg(feature = "ui")]
    Canvas,
}

#[derive(Clone)]
struct LayerCandidates {
    cursor: PresentationCursor,
    layers: [BTreeMap<u32, Candidate>; 32],
    owners: FxHashMap<ObjectHandle, (u8, Vec<u32>)>,
}

impl LayerCandidates {
    fn rebuild(world: &World, cursor: PresentationCursor) -> Self {
        let mut index = Self {
            cursor,
            layers: Default::default(),
            owners: FxHashMap::default(),
        };
        for candidate in world
            .published_components()
            .filter_map(|held| world.candidate(held))
        {
            index.insert(candidate);
        }
        index
    }

    fn refresh(&mut self, world: &World, dirty: BTreeSet<ObjectHandle>) {
        // Remove every old slot before reinserting; a retired slot can now belong to another owner.
        for owner in &dirty {
            if let Some((layer, slots)) = self.owners.remove(owner) {
                for slot in slots {
                    self.layers[usize::from(layer)].remove(&slot);
                }
            }
        }
        for owner in dirty {
            if let Ok(object) = world.live_object(owner)
                && !world.is_unpublished(owner)
            {
                for candidate in object
                    .components
                    .iter()
                    .filter_map(|&handle| world.component(handle).ok())
                    .filter_map(|held| world.candidate(held))
                {
                    self.insert(candidate);
                }
            }
        }
    }

    fn insert(&mut self, candidate: Candidate) {
        let layer = candidate.layer;
        let slot = candidate.handle.0.slot;
        self.layers[usize::from(layer)].insert(slot, candidate);
        self.owners
            .entry(candidate.owner)
            .or_insert_with(|| (layer, Vec::new()))
            .1
            .push(slot);
    }

    fn selected(&self, mask: u32) -> impl Iterator<Item = Candidate> + '_ {
        let mut selected: Vec<_> = self
            .layers
            .iter()
            .enumerate()
            .filter(|(layer, _)| mask & (1 << layer) != 0)
            .flat_map(|(_, layer)| layer.values().copied())
            .collect();
        // The source arena enumerates slots, independent of layer and slot generation.
        if mask.count_ones() > 1 {
            selected.sort_unstable_by_key(|candidate| candidate.handle.0.slot);
        }
        selected.into_iter()
    }
}

/// How many culling masks keep their renderers across frames.
const MAX_KEPT_MASKS: usize = 64;

/// What a set build reads about canvas ancestors. Without UI there is nothing to keep.
#[cfg(feature = "ui")]
type Ancestry = WorldGraphics;
#[cfg(not(feature = "ui"))]
#[derive(Clone, Default)]
struct Ancestry {}

/// A capture, the mask cache and the renderer table can all hold the same ordered list.
pub(crate) type RenderSet = SharedSection<Vec<ComponentHandle>>;

/// The sets the frame's camera renders drew with, and which record drew with which.
#[derive(Clone)]
pub(crate) struct RenderSets {
    /// The immutable distinct sets, in the order the frame first needed them.
    sets: Vec<RenderSet>,
    /// The set of the camera render at each index of the frame's work.
    records: BTreeMap<u32, u32>,
    /// The sets this frame holds, by culling mask.
    by_mask: BTreeMap<u32, u32>,
    /// The renderers drawable on each culling mask, kept across frames. A frame that needs a
    /// kept mask gets the same handles in the same order, with no walk of the candidates.
    kept: BTreeMap<u32, RenderSet>,
    /// The `drawable_epoch` that `by_mask` and `kept` belong to.
    epoch: u64,
    candidates: Option<LayerCandidates>,
    /// The canvas ancestors the epoch's set builds have read. Whether a canvas renderer is
    /// admitted depends only on inputs that change the drawable epoch, so the builds for every
    /// mask of one epoch share these reads.
    ancestry: Option<Ancestry>,
}

/// What a frame's camera renders captured, drained for the snapshot.
pub(crate) struct CapturedSets {
    pub(crate) sets: Vec<RenderSet>,
    pub(crate) records: BTreeMap<u32, u32>,
}

impl RenderSets {
    pub(crate) const fn new() -> Self {
        Self {
            sets: Vec::new(),
            records: BTreeMap::new(),
            by_mask: BTreeMap::new(),
            kept: BTreeMap::new(),
            epoch: 0,
            candidates: None,
            ancestry: None,
        }
    }

    fn push_set(&mut self, drawn: RenderSet) -> Result<u32, crate::WorldError> {
        let set = index_of(self.sets.len())?;
        self.sets.push(drawn);
        Ok(set)
    }

    /// Ends the frame's sets. The kept renderers stay for the next frame.
    pub(crate) fn clear(&mut self) {
        self.sets.clear();
        self.records.clear();
        self.by_mask.clear();
    }

    /// Drops every set, kept or held, because the drawable renderers may have changed.
    fn invalidate(&mut self) {
        self.by_mask.clear();
        self.kept.clear();
        self.ancestry = None;
    }

    /// Keeps `drawn` for later frames. Masks come from scripts, so the number kept is bounded.
    fn keep(&mut self, mask: u32, drawn: RenderSet) {
        if self.kept.len() >= MAX_KEPT_MASKS {
            self.kept.clear();
        }
        self.kept.insert(mask, drawn);
    }
}

impl World {
    /// Notes that a change may have altered which renderers are drawable: an object's activity,
    /// parent or layer, or a component that decides drawing (see
    /// [`ComponentDesc::draw_input`]).
    pub(crate) fn note_drawables_changed(&mut self) {
        self.graphics.drawable_epoch += 1;
        if let Some(metrics) = &mut self.graphics.graphics_measurements {
            metrics.drawable_epoch_bumps += 1;
        }
    }

    /// Notes a component going from the draw input `before` to `after` (see
    /// [`ComponentDesc::draw_input`]), where a component that was not there or is not there now
    /// contributes none. Only a change of draw input alters the drawable renderers, and that
    /// includes a renderer replaced by one of another kind, which a flag could not tell apart.
    pub(crate) fn note_drawable_edit(
        &mut self,
        before: Option<DrawInput>,
        after: Option<DrawInput>,
    ) {
        if before != after {
            self.note_drawables_changed();
        }
    }

    /// Takes what the frame's camera renders captured. [`World::take_offscreen`], which a take
    /// follows, drops the sets by mask along with the rest of the frame.
    pub(crate) fn take_render_sets(&mut self) -> CapturedSets {
        let state = &mut self.graphics.render_sets;
        CapturedSets {
            sets: std::mem::take(&mut state.sets),
            records: std::mem::take(&mut state.records),
        }
    }

    /// Fixes the renderers the camera render or culling about to be recorded at index `record` of
    /// the frame's work draws. A camera render uses its camera's culling mask and a culling its
    /// own. A camera render whose camera is not readable keeps no set, and the snapshot gives it no
    /// camera to draw with.
    pub(super) fn capture_render_set(
        &mut self,
        work: &OffscreenWork,
        record: usize,
    ) -> Result<(), crate::WorldError> {
        let mask = match work {
            OffscreenWork::CameraRender { camera, .. } => {
                match self.component(*camera).map(|held| &held.desc) {
                    Ok(ComponentDesc::Camera(settings)) => settings.culling_mask,
                    _ => return Ok(()),
                }
            }
            OffscreenWork::Cull { culling_mask, .. } => *culling_mask,
            _ => return Ok(()),
        };
        let set = self.set_for(mask)?;
        self.graphics
            .render_sets
            .records
            .insert(index_of(record)?, set);
        Ok(())
    }

    /// The index of the set for `mask`: the one this frame already holds, or a new one made from
    /// the renderers kept since the drawable renderers last changed, or built from the candidates.
    fn set_for(&mut self, mask: u32) -> Result<u32, crate::WorldError> {
        // A staged capture may see uncommitted data. Keep its set, but never reuse it or
        // advance the committed index: rollback drops the pending ledger events.
        if self.staging.is_some() {
            self.count_renderer_scan();
            self.count_set(|metrics| &mut metrics.render_set_builds);
            let drawable = self.capture_candidates(
                self.published_components()
                    .filter(|held| self.layer_admits(mask, held.object))
                    .filter_map(|held| self.candidate(held)),
                &mut Ancestry::default(),
            );
            return self.graphics.render_sets.push_set(drawable.into());
        }
        self.sync_layer_candidates();
        if self.graphics.render_sets.epoch != self.graphics.drawable_epoch {
            self.graphics.render_sets.epoch = self.graphics.drawable_epoch;
            self.graphics.render_sets.invalidate();
        }
        if let Some(set) = self.graphics.render_sets.by_mask.get(&mask) {
            let set = *set;
            self.count_set(|metrics| &mut metrics.render_set_reuses);
            return Ok(set);
        }
        if let Some(drawn) = self.graphics.render_sets.kept.get(&mask).cloned() {
            let state = &mut self.graphics.render_sets;
            let set = state.push_set(drawn)?;
            state.by_mask.insert(mask, set);
            self.count_set(|metrics| &mut metrics.render_set_reuses);
            return Ok(set);
        }
        self.count_set(|metrics| &mut metrics.render_set_builds);
        let mut ancestry = self
            .graphics
            .render_sets
            .ancestry
            .take()
            .unwrap_or_default();
        let candidates = match self.graphics.render_sets.candidates.take() {
            Some(candidates) => candidates,
            None => {
                LayerCandidates::rebuild(self, PresentationCursor(self.next_presentation_change))
            }
        };
        let drawn: RenderSet = self
            .capture_candidates(candidates.selected(mask), &mut ancestry)
            .into();
        let state = &mut self.graphics.render_sets;
        state.candidates = Some(candidates);
        state.ancestry = Some(ancestry);
        state.keep(mask, drawn.clone());
        let set = state.push_set(drawn)?;
        state.by_mask.insert(mask, set);
        Ok(set)
    }

    fn sync_layer_candidates(&mut self) {
        let index = &self.graphics.render_sets.candidates;
        let cursor = index
            .as_ref()
            .map_or(PresentationCursor::default(), |index| index.cursor);
        if index.is_some() && cursor.0 == self.next_presentation_change {
            return;
        }
        let mut indexed = self.graphics.render_sets.candidates.take();
        let changes = self.changes_since(cursor, PresentationKinds::ALL);
        match (&mut indexed, changes) {
            (Some(index), PresentationChanges::Changes { cursor, changes }) => {
                let mut dirty = BTreeSet::new();
                for change in changes {
                    match change.kind {
                        PresentationKind::Activity | PresentationKind::Render => {
                            dirty.insert(change.object);
                        }
                        _ => {}
                    }
                    // Pending sprites leave sets immediately, unlike pending mesh renderers.
                    if change.kind == PresentationKind::Render && change.deleted {
                        self.graphics.render_sets.invalidate();
                    }
                }
                index.refresh(self, dirty);
                index.cursor = cursor;
            }
            (
                _,
                PresentationChanges::Changes { cursor, .. }
                | PresentationChanges::FullResync { cursor },
            ) => {
                self.count_renderer_scan();
                self.graphics.render_sets.invalidate();
                indexed = Some(LayerCandidates::rebuild(self, cursor));
            }
        }
        self.graphics.render_sets.candidates = indexed;
    }

    fn count_set(&mut self, counter: impl FnOnce(&mut GraphicsMeasurements) -> &mut u64) {
        if let Some(metrics) = &mut self.graphics.graphics_measurements {
            *counter(metrics) += 1;
        }
    }

    fn count_renderer_scan(&mut self) {
        if let Some(metrics) = &mut self.graphics.graphics_measurements {
            metrics.renderer_scans += 1;
        }
    }

    fn candidate(&self, component: &ComponentSnapshot) -> Option<Candidate> {
        let owner = component.object;
        let kind = match &component.desc {
            ComponentDesc::MeshRenderer(renderer) if self.drawn_mesh(owner, renderer).is_some() => {
                CandidateKind::Mesh
            }
            ComponentDesc::Sprite(renderer) if renderer.shows_in_lists() => CandidateKind::Sprite,
            #[cfg(feature = "ui")]
            ComponentDesc::CanvasRenderer(_)
                if component.desc.draw_input() == Some(DrawInput::ShownCanvasRenderer) =>
            {
                CandidateKind::Canvas
            }
            _ => return None,
        };
        Some(Candidate {
            owner,
            handle: component.handle,
            layer: self.object_layer(owner).ok()?,
            kind,
        })
    }

    fn capture_candidates(
        &self,
        selected: impl Iterator<Item = Candidate>,
        ancestry: &mut Ancestry,
    ) -> Vec<ComponentHandle> {
        let mut drawn = Vec::new();
        #[cfg(feature = "ui")]
        let mut canvases = Vec::new();
        #[cfg(not(feature = "ui"))]
        let _: &mut Ancestry = ancestry;
        for Candidate {
            owner,
            handle,
            kind,
            ..
        } in selected
        {
            match kind {
                CandidateKind::Mesh if self.active_in_hierarchy(owner).unwrap_or(false) => {
                    drawn.push(handle);
                }
                CandidateKind::Sprite
                    if !self.lifetime.components.contains(&handle)
                        && self.active_in_hierarchy(owner).unwrap_or(false) =>
                {
                    drawn.push(handle);
                }
                #[cfg(feature = "ui")]
                CandidateKind::Canvas if !self.lifetime.components.contains(&handle) => {
                    if let Ok(ComponentSnapshot {
                        desc: ComponentDesc::CanvasRenderer(renderer),
                        ..
                    }) = self.component(handle)
                        && ancestry.admits(self, owner, renderer)
                    {
                        canvases.push((owner, handle));
                    }
                }
                _ => {}
            }
        }
        #[cfg(feature = "ui")]
        drawn.extend(WorldGraphics::ordered(self, canvases));
        drawn
    }

    /// The renderers that draw now on a layer `mask` admits.
    #[cfg(test)]
    fn drawable_renderers(&self, mask: u32) -> Vec<ComponentHandle> {
        let mut drawn = Vec::new();
        #[cfg(feature = "ui")]
        let (mut ancestry, mut canvases) = (WorldGraphics::default(), Vec::new());
        for component in self.published_components() {
            let object = component.object;
            match &component.desc {
                ComponentDesc::MeshRenderer(renderer)
                    if self.admits(mask, object) && self.drawn_mesh(object, renderer).is_some() =>
                {
                    drawn.push(component.handle);
                }
                ComponentDesc::Sprite(renderer)
                    if renderer.shows_in_lists()
                        && !self.lifetime.components.contains(&component.handle)
                        && self.admits(mask, object) =>
                {
                    drawn.push(component.handle);
                }
                #[cfg(feature = "ui")]
                ComponentDesc::CanvasRenderer(renderer)
                    if component.desc.draw_input() == Some(DrawInput::ShownCanvasRenderer)
                        && !self.lifetime.components.contains(&component.handle)
                        && self.layer_admits(mask, object)
                        && ancestry.admits(self, object, renderer) =>
                {
                    canvases.push((object, component.handle));
                }
                _ => {}
            }
        }
        #[cfg(feature = "ui")]
        drawn.extend(WorldGraphics::ordered(self, canvases));
        drawn
    }

    /// Whether `object` is active in the hierarchy on a layer `mask` admits.
    #[cfg(test)]
    fn admits(&self, mask: u32, object: ObjectHandle) -> bool {
        self.layer_admits(mask, object) && self.active_in_hierarchy(object).unwrap_or(false)
    }

    fn layer_admits(&self, mask: u32, object: ObjectHandle) -> bool {
        let Ok(layer) = self.object_layer(object) else {
            return false;
        };
        mask.checked_shr(u32::from(layer))
            .is_some_and(|bits| bits & 1 == 1)
    }

    /// The identity of the mesh `renderer` draws when it is switched on, or `None` when it is not
    /// enabled and not forced off, or has no drawn mesh. Whether the object is active is a separate
    /// question.
    fn drawn_mesh(&self, object: ObjectHandle, renderer: &MeshRenderer) -> Option<u64> {
        if renderer.shows() {
            self.renderer_mesh(object, renderer)
        } else {
            None
        }
    }

    /// The identity of the mesh `renderer` on `object` names, whatever its switches say: a mesh
    /// renderer's is its object's mesh filter's, and a skinned or particle renderer's its own.
    /// Every list of drawn renderers asks here, so they agree.
    pub(crate) fn renderer_mesh(
        &self,
        object: ObjectHandle,
        renderer: &MeshRenderer,
    ) -> Option<u64> {
        match renderer.kind {
            RendererKind::Mesh => self.filter_mesh(object),
            RendererKind::Skinned | RendererKind::Particle => renderer.own_mesh(),
        }
    }

    /// The drawn mesh of the object's mesh filter, when it has one with a mesh.
    pub(crate) fn filter_mesh(&self, object: ObjectHandle) -> Option<u64> {
        let stored = self.live_object(object).ok()?;
        stored
            .components
            .iter()
            .rev()
            .filter_map(|handle| self.component_store().get(handle.0))
            .find_map(|component| match &component.desc {
                ComponentDesc::MeshFilter(filter) => filter_draws(filter),
                _ => None,
            })
    }
}

#[cfg(test)]
mod tests;
