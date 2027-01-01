use std::collections::BTreeSet;

use rustc_hash::{FxHashMap, FxHashSet};

use super::super::render_sets::RenderSet;
use super::resources::renderer_materials;
use super::{GraphicsSnapshot, HeldViews, RendererBuilder, RendererView, RendererViews, rebuilt};
use crate::graphics::{MaterialId, TakePhase};
use crate::presentation_revisions::{ACTIVITY, ENABLED, HIERARCHY, PresentationChange};
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, PresentationKind, World, WorldError};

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
    stale: FxHashSet<ComponentHandle>,
    /// The part of `stale` whose own description may differ, so its links may have moved.
    restyled: FxHashSet<ComponentHandle>,
}

#[derive(Clone, Default)]
struct RendererDependencies {
    by_object: FxHashMap<ObjectHandle, Vec<ComponentHandle>>,
    /// All captured canvas leaves, including ones without a representable view.
    canvas: FxHashSet<ComponentHandle>,
}

impl RendererDependencies {
    fn read(world: &World, handles: impl Iterator<Item = ComponentHandle>) -> Self {
        let mut dependencies = Self::default();
        for handle in handles {
            let Ok(component) = world.component(handle) else {
                continue;
            };
            #[cfg(feature = "ui")]
            if matches!(component.desc, ComponentDesc::CanvasRenderer(_)) {
                dependencies.canvas.insert(handle);
            }
            dependencies.add(world, handle, component.object);
            if let ComponentDesc::MeshRenderer(renderer) = &component.desc
                && let Some(root) = renderer.skin.root
            {
                dependencies.add(world, handle, root.bone);
            }
        }
        dependencies
    }

    fn add(&mut self, world: &World, handle: ComponentHandle, object: ObjectHandle) {
        let mut node = Some(object);
        while let Some(object) = node {
            #[cfg(test)]
            LINK_VISITS.with(|visits| visits.set(visits.get() + 1));
            let handles = self.by_object.entry(object).or_default();
            if handles.last() == Some(&handle) {
                break;
            }
            handles.push(handle);
            node = world.parent(object).ok().flatten();
        }
    }

    /// Links `handle` to the chain of its skin root, which an edit may have changed. A link to
    /// the previous root stays: it only makes a later move of that bone re-read the renderer.
    /// The renderer's own chain cannot have changed without a hierarchy revision.
    fn relink(&mut self, world: &World, handle: ComponentHandle) {
        let Ok(component) = world.component(handle) else {
            return;
        };
        let ComponentDesc::MeshRenderer(renderer) = &component.desc else {
            return;
        };
        let Some(root) = renderer.skin.root else {
            return;
        };
        let mut node = Some(root.bone);
        while let Some(object) = node {
            #[cfg(test)]
            LINK_VISITS.with(|visits| visits.set(visits.get() + 1));
            let handles = self.by_object.entry(object).or_default();
            if handles.contains(&handle) {
                break;
            }
            handles.push(handle);
            node = world.parent(object).ok().flatten();
        }
    }

    /// The renderers a placement, rect or render change may have altered.
    fn dirty(&self, changes: &[PresentationChange], revisions_changed: bool) -> Dirty {
        let mut dirty = Dirty::default();
        let mut invalidate_canvas = revisions_changed;
        for change in changes {
            invalidate_canvas |= change.deleted || change.kind != PresentationKind::Transform;
            let restyle = match change.kind {
                PresentationKind::Transform | PresentationKind::Rect => false,
                PresentationKind::Render => true,
                _ => continue,
            };
            let Some(handles) = self.by_object.get(&change.object) else {
                continue;
            };
            dirty.stale.extend(handles);
            if restyle {
                dirty.restyled.extend(handles);
            }
        }
        // Every captured leaf is linked to its object and all its ancestors. Only an
        // independent transform can leave the whole canvas untouched after an edit.
        if !self.canvas.is_empty() && (invalidate_canvas || !self.canvas.is_disjoint(&dirty.stale))
        {
            dirty.stale.extend(&self.canvas);
        }
        dirty
    }

    /// Whether a hierarchy, activity or enabled change names an object a view reads: a captured
    /// renderer's object, an ancestor of one, or a skin root's chain.
    fn layout_changed(&self, changes: &[PresentationChange]) -> bool {
        changes.iter().any(|change| {
            matches!(
                change.kind,
                PresentationKind::Hierarchy
                    | PresentationKind::Activity
                    | PresentationKind::Enabled
            ) && self.by_object.contains_key(&change.object)
        })
    }
}

#[derive(Clone)]
pub(super) struct RetainedRenderers {
    handles: Option<Vec<RenderSet>>,
    revisions: RendererRevisions,
    dependencies: RendererDependencies,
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
        Ok(installed)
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
    /// ledger names (see [`Self::refusal`]), and the canvas leaves are re-read whole.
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
        Ok(Self::from_builder(world, handles, builder, false))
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
        self,
        world: &mut World,
        handles: &[RenderSet],
        stale: Option<&FxHashSet<ComponentHandle>>,
    ) -> Result<RendererBuilder, WorldError> {
        let held = HeldViews {
            indices: &self.indices,
            views: self.views.views.into_iter().map(Some).collect(),
            revisions: self.views.revisions.into_iter().map(Some).collect(),
            content_revisions: self.views.content_revisions.into_iter().map(Some).collect(),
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
        self.dependencies.dirty(changes, revisions_changed)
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
            ) && let Some(handles) = self.dependencies.by_object.get(&change.object)
            {
                stale.extend(handles);
            }
        }
        stale
    }

    fn read(
        world: &mut World,
        handles: &[RenderSet],
        held: Option<Self>,
        interpolating: bool,
    ) -> Result<Self, WorldError> {
        let builder = match held {
            Some(held) => held.read_over(world, handles, None)?,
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
            RendererDependencies::default()
        } else {
            RendererDependencies::read(world, builder.indices.keys().copied())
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
    /// same lists. Canvas dependencies are checked by [`RendererDependencies::dirty`].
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
        for &handle in &dirty.stale {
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
        for handle in dirty.restyled {
            self.dependencies.relink(world, handle);
        }
        // The revisions this table was checked against are now what it reflects. The resource
        // revisions stay: a view read may have created a material, which the next take notices.
        let now = RendererRevisions::read(world);
        self.revisions.layout = now.layout;
        self.revisions.drawable = now.drawable;
        self.revisions.unattributed = now.unattributed;
        if !dirty.stale.is_empty() {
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
