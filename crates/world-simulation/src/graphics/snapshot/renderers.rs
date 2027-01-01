use std::collections::BTreeSet;

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::render_sets::RenderSet;
use super::renderer_links::{Below, RendererLinks};
use super::resources::renderer_materials;
use super::{GraphicsSnapshot, HeldViews, RendererBuilder, RendererView, RendererViews, rebuilt};
use crate::graphics::{MaterialId, TakePhase};
use crate::presentation_revisions::{ACTIVITY, ENABLED, HIERARCHY, PresentationChange};
use crate::{ComponentHandle, PresentationKind, World, WorldError};

#[derive(Clone, PartialEq, Eq)]
struct RendererRevisions {
    layout: [u64; 3],
    drawable: u64,
    material_membership: u64,
    sprite_shader: u64,
    /// Layout bumps that name no object in the change ledger.
    unattributed: u64,
}

impl RendererRevisions {
    fn read(world: &World) -> Self {
        let revisions = world.presentation_revisions();
        Self {
            layout: [
                revisions[HIERARCHY],
                revisions[ENABLED],
                revisions[ACTIVITY],
            ],
            drawable: world.graphics.drawable_epoch,
            material_membership: world.graphics.material_membership,
            sprite_shader: world.graphics.shader_revision,
            unattributed: world.graphics.unattributed_layout,
        }
    }

    fn layout_matches(&self, now: &Self) -> bool {
        self.layout == now.layout && self.drawable == now.drawable
    }

    fn resources_match(&self, now: &Self) -> bool {
        self.material_membership == now.material_membership
            && self.sprite_shader == now.sprite_shader
    }
}

/// The captured renderers an edit leaves to re-read.
#[derive(Default)]
struct Dirty {
    /// Renderers whose placement or description may differ.
    stale: Below,
    /// The part of `stale` whose own description may differ, so its links may have moved.
    restyled: Below,
}

#[derive(Clone)]
pub(super) struct RetainedRenderers {
    handles: Option<Vec<RenderSet>>,
    revisions: RendererRevisions,
    dependencies: RendererLinks,
    indices: FxHashMap<ComponentHandle, Option<u32>>,
    views: RendererViews,
    materials: BTreeSet<MaterialId>,
}

impl RetainedRenderers {
    pub(super) fn update<'a>(
        cache: &'a mut Option<Self>,
        world: &mut World,
        handles: &[RenderSet],
        changes: &[PresentationChange],
    ) -> Result<&'a Self, WorldError> {
        let started = world.graphics.phase_start();
        let interpolating = world.has_step_poses() && handles.iter().any(|set| !set.is_empty());
        let mut refusal = match cache.as_ref() {
            _ if interpolating => Some("interpolating"),
            None => Some("cold"),
            Some(held) => held.refusal(world, handles, changes),
        };
        world.graphics.phase_end(TakePhase::RendererScan, started);
        if refusal.is_none()
            && let Some(held) = cache.as_mut()
        {
            let started = world.graphics.phase_start();
            let refreshed = held.refresh(world, changes);
            world
                .graphics
                .phase_end(TakePhase::RendererRefresh, started);
            if !refreshed? {
                refusal = Some("view");
            }
        }
        if refusal.is_none()
            && let Some(held) = cache
        {
            #[cfg(test)]
            held.assert_links(world);
            return Ok(held);
        }
        world
            .graphics
            .note_renderer_rebuild(refusal.unwrap_or("view"));
        let started = world.graphics.phase_start();
        let (read, section) = match cache.take() {
            Some(held) if !interpolating && held.can_merge(world) => {
                (held.merge(world, handles, changes), "renderer merge")
            }
            held => (Self::read(world, handles, held, interpolating), "renderers"),
        };
        world
            .graphics
            .phase_end(TakePhase::RendererRebuild, started);
        let installed = cache.insert(read?);
        rebuilt(world, section);
        #[cfg(test)]
        installed.assert_links(world);
        Ok(installed)
    }

    /// The edited links must be the ones a full read gives. Leaves the visit count as it was.
    #[cfg(test)]
    fn assert_links(&self, world: &World) {
        if self.handles.is_some() {
            let visits = renderer_link_visits();
            let fresh = RendererLinks::read(world, self.indices.keys().copied());
            assert!(self.dependencies == fresh, "the renderer links went stale");
            LINK_VISITS.with(|count| count.set(visits));
        }
    }

    /// Whether a new table can be merged from this one: every view this table holds was read
    /// against the same resources, and every layout bump since is named in the change ledger.
    fn can_merge(&self, world: &World) -> bool {
        let now = RendererRevisions::read(world);
        self.handles.is_some()
            && self.revisions.resources_match(&now)
            && self.revisions.unattributed == now.unattributed
    }

    /// The table for `handles`, re-reading only the renderers a change can have altered and
    /// reusing every other held view. It equals a full read: a view depends only on what the
    /// ledger names (see [`Self::refusal`]), and the canvas leaves are re-read whole. The links
    /// are edited the same way, because a changed parent is a hierarchy change in the ledger.
    fn merge(
        mut self,
        world: &mut World,
        handles: &[RenderSet],
        changes: &[PresentationChange],
    ) -> Result<Self, WorldError> {
        if changes.is_empty()
            && self.revisions == RendererRevisions::read(world)
            && let Some(sets) = self.remap_sets(handles)
        {
            self.views.sets = sets.into();
            self.handles = Some(handles.to_vec());
            return Ok(self);
        }
        let stale = self.merge_stale(world, changes);
        let builder = self.read_over(world, handles, Some(&stale))?;
        let held = std::mem::replace(&mut self.indices, builder.indices);
        self.dependencies.reparent(world, changes);
        for &handle in held.keys() {
            if !self.indices.contains_key(&handle) {
                self.dependencies.remove_renderer(handle);
            }
        }
        for &handle in self.indices.keys() {
            if stale.contains(&handle) || !held.contains_key(&handle) {
                self.dependencies.set_anchors(world, handle);
            }
        }
        self.materials = renderer_materials(&builder.listing.views).collect();
        self.views = builder.listing;
        self.handles = Some(handles.to_vec());
        self.revisions = RendererRevisions::read(world);
        Ok(self)
    }

    /// Keep the view table only if the new sets visit every old handle in first-seen order.
    /// A captured handle without a view still needs the normal merge to check it again.
    fn remap_sets(&self, handles: &[RenderSet]) -> Option<Vec<Vec<u32>>> {
        if self.indices.len() != self.views.views.len() {
            return None;
        }
        let mut sets = Vec::with_capacity(handles.len());
        let mut next = 0;
        for set in handles {
            let mut indices = Vec::with_capacity(set.len());
            for handle in set {
                let index = (*self.indices.get(handle)?)?;
                // Smaller indices repeat a prior selection. A gap would reorder the table.
                if index as usize > next {
                    return None;
                }
                if index as usize == next {
                    next += 1;
                }
                indices.push(index);
            }
            sets.push(indices);
        }
        (next == self.indices.len()).then_some(sets)
    }

    /// Lists `handles`, reading the `stale` ones again, or all of them for `None`. A view equal to
    /// the held one keeps its revision.
    fn read_over(
        &mut self,
        world: &mut World,
        handles: &[RenderSet],
        stale: Option<&FxHashSet<ComponentHandle>>,
    ) -> Result<RendererBuilder, WorldError> {
        let held = HeldViews {
            indices: &self.indices,
            views: std::mem::take(&mut self.views.views)
                .into_iter()
                .map(Some)
                .collect(),
            revisions: std::mem::take(&mut self.views.revisions)
                .into_iter()
                .map(Some)
                .collect(),
            content_revisions: std::mem::take(&mut self.views.content_revisions)
                .into_iter()
                .map(Some)
                .collect(),
            stale,
        };
        RendererBuilder::merge(world, handles, Some(held))
    }

    /// Makes the next update read every renderer again. The views stay, for their revisions.
    pub(super) fn expire(&mut self) {
        self.handles = None;
    }

    fn dirty(&self, world: &World, changes: &[PresentationChange]) -> Dirty {
        let revisions_changed = !self.dependencies.canvas.is_empty()
            && self.revisions != RendererRevisions::read(world);
        let (stale, restyled) = self.dependencies.dirty(changes, revisions_changed);
        Dirty { stale, restyled }
    }

    /// The same entries as a refresh, plus renderers under objects named by layout edits.
    fn merge_stale(
        &self,
        world: &World,
        changes: &[PresentationChange],
    ) -> FxHashSet<ComponentHandle> {
        let mut stale = self.dirty(world, changes).stale;
        for change in changes {
            if matches!(
                change.kind,
                PresentationKind::Hierarchy
                    | PresentationKind::Activity
                    | PresentationKind::Enabled
            ) {
                self.dependencies.add_below(change.object, &mut stale);
            }
        }
        stale.renderers
    }

    fn read(
        world: &mut World,
        handles: &[RenderSet],
        held: Option<Self>,
        interpolating: bool,
    ) -> Result<Self, WorldError> {
        let builder = match held {
            Some(mut held) => held.read_over(world, handles, None)?,
            None => RendererBuilder::read(world, handles)?,
        };
        Ok(Self::from_builder(world, handles, builder, interpolating))
    }

    fn from_builder(
        world: &World,
        handles: &[RenderSet],
        builder: RendererBuilder,
        interpolating: bool,
    ) -> Self {
        let materials = renderer_materials(&builder.listing.views).collect();
        let dependencies = if interpolating {
            RendererLinks::default()
        } else {
            RendererLinks::read(world, builder.indices.keys().copied())
        };
        Self {
            handles: (!interpolating).then(|| handles.to_vec()),
            revisions: RendererRevisions::read(world),
            dependencies,
            indices: builder.indices,
            views: builder.listing,
            materials,
        }
    }

    /// Whether the table can serve this take by re-reading entries. The captured sets must be the
    /// same lists. Canvas dependencies are checked by [`RendererLinks::dirty`].
    ///
    /// Otherwise a view reads its renderer's description, its object's layer, its placement and
    /// its materials. A change to the description or layer records a render change on the
    /// renderer's object; one to a placement a transform or rect change on that object or an
    /// ancestor. Those changes are re-read from the ledger, which names every object a revision
    /// bump concerns: hierarchy, activity and enabled bumps record a change of that kind, or for
    /// a layer a render change, on their object; only the counted unattributed bumps record none.
    /// The drawable epoch bumps with the same changes, and with a change to which renderers are
    /// drawable, which the equal captured sets already exclude. A bump therefore needs a rebuild
    /// only when a hierarchy, activity or enabled change names an object the views read.
    /// Material and sprite shader revisions stay exact, because a destroyed material or shader
    /// reaches views without a change on any object.
    /// Why the held table cannot serve this take by re-reading entries, or `None` when it can.
    fn refusal(
        &self,
        world: &World,
        handles: &[RenderSet],
        changes: &[PresentationChange],
    ) -> Option<&'static str> {
        if self.handles.as_deref() != Some(handles) {
            return Some("handles");
        }
        let now = RendererRevisions::read(world);
        if !self.revisions.resources_match(&now) {
            return Some("resources");
        }
        let layout = self.revisions.layout_matches(&now)
            || (self.revisions.unattributed == now.unattributed
                && !self.dependencies.layout_changed(changes));
        (!layout).then_some("layout")
    }

    fn refresh(
        &mut self,
        world: &mut World,
        changes: &[PresentationChange],
    ) -> Result<bool, WorldError> {
        let dirty = self.dirty(world, changes);
        let mut reader = RendererBuilder::new(0);
        let mut materials_changed = false;
        for &handle in &dirty.stale.renderers {
            let (index, view) = match (self.indices[&handle], reader.read_view(world, handle)?) {
                (Some(index), Some(view)) => (index, view),
                // A leaf the canvas still cannot represent keeps its place.
                (None, None) if self.dependencies.canvas.contains(&handle) => continue,
                // Canvas placement can change whether a captured leaf is representable, and a
                // renderer that gains or loses its view moves every later index.
                _ => return Ok(false),
            };
            let previous = &self.views.views[index as usize];
            let view_changed = previous != &view;
            if !view_changed && Self::has_bit_exact_asset_placement(previous, &view) {
                continue;
            }
            if world.graphics.measuring() && self.views.views.is_shared() {
                let bytes = self.views.views.len() * std::mem::size_of::<RendererView>();
                world
                    .graphics
                    .count_renderer_cow_bytes(u64::try_from(bytes).unwrap_or(u64::MAX));
            }
            let content_changed = !super::renderer_content::same_content(previous, &view);
            materials_changed |= previous.materials != view.materials;
            if view_changed || content_changed {
                let next = world.graphics.next_renderer_revision();
                self.views.revisions.make_mut()[index as usize] = next;
                if content_changed {
                    self.views.content_revisions.make_mut()[index as usize] = next;
                }
            }
            self.views.views.make_mut()[index as usize] = view;
        }
        if materials_changed {
            self.materials = renderer_materials(&self.views.views).collect();
        }
        for handle in dirty.restyled.renderers {
            self.dependencies.set_anchors(world, handle);
        }
        // The revisions this table was checked against are now what it reflects. The resource
        // revisions stay: a view read may have created a material, which the next take notices.
        let now = RendererRevisions::read(world);
        self.revisions.layout = now.layout;
        self.revisions.drawable = now.drawable;
        self.revisions.unattributed = now.unattributed;
        if !dirty.stale.renderers.is_empty() {
            rebuilt(world, "renderer entries");
        }
        Ok(true)
    }

    fn has_bit_exact_asset_placement(previous: &RendererView, next: &RendererView) -> bool {
        matches!(&previous.mesh, super::RendererMesh::Asset(_))
            && matches!(&next.mesh, super::RendererMesh::Asset(_))
            && previous.property_block.is_none()
            && previous.slot_blocks.is_empty()
            && next.property_block.is_none()
            && next.slot_blocks.is_empty()
            && previous.local_to_world.map(f32::to_bits) == next.local_to_world.map(f32::to_bits)
            && match (previous.group_origin, next.group_origin) {
                (Some(previous), Some(next)) => {
                    previous.map(f32::to_bits) == next.map(f32::to_bits)
                }
                (None, None) => true,
                _ => false,
            }
    }

    pub(super) fn copy_into(&self, snapshot: &mut GraphicsSnapshot) -> &BTreeSet<MaterialId> {
        self.views.copy_into(snapshot);
        &self.materials
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static VIEW_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Resets the `read_view` counter. Tests call this before the take they count.
#[cfg(test)]
pub(super) fn reset_renderer_view_reads() {
    VIEW_READS.with(|reads| reads.set(0));
}

/// The `read_view` calls since the last reset, which a merge must keep to the changed entries.
#[cfg(test)]
pub(super) fn renderer_view_reads() -> usize {
    VIEW_READS.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    pub(super) static LINK_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_renderer_link_visits() {
    LINK_VISITS.with(|visits| visits.set(0));
}

#[cfg(test)]
pub(super) fn renderer_link_visits() -> usize {
    LINK_VISITS.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    pub(super) static BELOW_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The linked objects walked for the renderers below a change since the last call.
#[cfg(test)]
pub(super) fn take_renderer_below_walks() -> usize {
    BELOW_WALKS.with(std::cell::Cell::take)
}
