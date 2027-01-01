use rustc_hash::{FxHashMap, FxHashSet};

use super::super::render_sets::RenderSet;
#[cfg(test)]
use super::renderers;
use super::{
    DrawPlacement, GraphicsSnapshot, RendererView, SharedSection, index_of, renderer_view,
};
use crate::graphics::sprite_view;
use crate::{ComponentDesc, ComponentHandle, World, WorldError};

/// The renderers a snapshot lists, and the sets of its records as indices into them.
#[derive(Clone, Default)]
pub struct RendererViews {
    pub(super) views: SharedSection<Vec<RendererView>>,
    pub(super) sets: SharedSection<Vec<Vec<u32>>>,
    /// One revision per view in `views`, in the same order. Revisions are identity, not
    /// content, so content equality of snapshots ignores them.
    pub(super) revisions: SharedSection<Vec<u64>>,
    pub(super) content_revisions: SharedSection<Vec<u64>>,
    pub(super) skinned_not_drawn: u32,
    pub(super) unsupported_clips: u32,
}

impl super::super::GraphicsState {
    pub(super) fn next_renderer_revision(&mut self) -> u64 {
        self.renderer_revision = self.renderer_revision.saturating_add(1);
        self.renderer_revision
    }
}

impl RendererViews {
    pub(super) fn copy_into(&self, snapshot: &mut GraphicsSnapshot) {
        snapshot.renderers.clone_from(&self.views);
        snapshot.renderer_revisions.clone_from(&self.revisions);
        snapshot
            .renderer_content_revisions
            .clone_from(&self.content_revisions);
        snapshot.renderer_sets.clone_from(&self.sets);
        snapshot.skinned_not_drawn = self.skinned_not_drawn;
        snapshot.canvas_unsupported_clips = self.unsupported_clips;
    }
}

/// The views of a held renderer table that a merge may reuse: an entry is reused once, for its
/// handle, unless the handle is stale. A reused view carries its held revision.
pub struct HeldViews<'a> {
    pub(super) indices: &'a FxHashMap<ComponentHandle, Option<u32>>,
    pub(super) views: Vec<Option<RendererView>>,
    pub(super) revisions: Vec<Option<u64>>,
    pub(super) content_revisions: Vec<Option<u64>>,
    pub(super) stale: Option<&'a FxHashSet<ComponentHandle>>,
}

impl HeldViews<'_> {
    pub(super) fn reuse(&mut self, handle: ComponentHandle) -> Option<(RendererView, u64, u64)> {
        if self.stale.is_none_or(|stale| stale.contains(&handle)) {
            return None;
        }
        let index = (*self.indices.get(&handle)?)?;
        let view = self.views.get_mut(index as usize)?.take()?;
        let revision = self.revisions.get_mut(index as usize)?.take()?;
        let content_revision = self.content_revisions.get_mut(index as usize)?.take()?;
        Some((view, revision, content_revision))
    }

    fn unchanged(
        &self,
        handle: ComponentHandle,
        view: &RendererView,
    ) -> Option<(Option<u64>, u64)> {
        let index = (*self.indices.get(&handle)?)? as usize;
        let held = self.views.get(index)?.as_ref()?;
        let revision = self.revisions.get(index)?.as_ref().copied()?;
        let content_revision = self.content_revisions.get(index)?.as_ref().copied()?;
        if held == view {
            Some((Some(revision), content_revision))
        } else if super::renderer_content::same_content(held, view) {
            Some((None, content_revision))
        } else {
            None
        }
    }
}

pub struct RendererBuilder {
    pub(super) listing: RendererViews,
    pub(super) placement: DrawPlacement,
    pub(super) indices: FxHashMap<ComponentHandle, Option<u32>>,
}

/// The renderers of the `captured` sets, each listed once, and the sets as indices into them. A
/// renderer the world no longer holds, or that no longer has a mesh, is left out of its set, and
/// so is a skinned renderer with no placement, which is noted in `unplaced`. The renderer is read
/// as it is now: the set fixes which renderers draw, and the view says what they draw.
#[cfg(any(test, all(debug_assertions, feature = "verify-graphics-snapshot")))]
pub(super) fn renderer_views(
    world: &mut World,
    captured: &[RenderSet],
) -> Result<RendererViews, WorldError> {
    Ok(RendererBuilder::read(world, captured)?.listing)
}

impl RendererBuilder {
    pub(super) fn new(set_count: usize) -> Self {
        Self {
            listing: RendererViews {
                sets: Vec::with_capacity(set_count).into(),
                ..Default::default()
            },
            placement: DrawPlacement::new(),
            indices: FxHashMap::default(),
        }
    }

    pub(super) fn read(world: &mut World, captured: &[RenderSet]) -> Result<Self, WorldError> {
        Self::merge(world, captured, None)
    }

    /// Lists the captured sets like [`Self::read`], reusing `held` views where it can.
    pub(super) fn merge(
        world: &mut World,
        captured: &[RenderSet],
        mut held: Option<HeldViews<'_>>,
    ) -> Result<Self, WorldError> {
        let mut builder = Self::new(captured.len());
        let mut views = Vec::with_capacity(held.as_ref().map_or(0, |table| table.views.len()));
        let mut revisions =
            Vec::with_capacity(held.as_ref().map_or(0, |table| table.revisions.len()));
        let mut content_revisions = Vec::with_capacity(
            held.as_ref()
                .map_or(0, |table| table.content_revisions.len()),
        );
        if let Some(table) = held.as_ref() {
            builder.indices.reserve(table.indices.len());
        }
        for set in captured {
            let indices = builder.set_indices(
                world,
                set,
                held.as_mut(),
                &mut views,
                &mut revisions,
                &mut content_revisions,
            )?;
            builder.listing.sets.make_mut().push(indices);
        }
        builder.listing.views = views.into();
        builder.listing.revisions = revisions.into();
        builder.listing.content_revisions = content_revisions.into();
        Ok(builder)
    }

    /// Each handle is read at most once, including ones that produced no view.
    fn set_indices(
        &mut self,
        world: &mut World,
        set: &[ComponentHandle],
        mut held: Option<&mut HeldViews<'_>>,
        views: &mut Vec<RendererView>,
        revisions: &mut Vec<u64>,
        content_revisions: &mut Vec<u64>,
    ) -> Result<Vec<u32>, WorldError> {
        let mut indices = Vec::with_capacity(set.len());
        for &handle in set {
            if let Some(known) = self.indices.get(&handle) {
                indices.extend(known);
                continue;
            }
            let reused = held.as_deref_mut().and_then(|held| held.reuse(handle));
            let (view, reused_revision, reused_content_revision) =
                if let Some((view, revision, content_revision)) = reused {
                    (Some(view), Some(revision), Some(content_revision))
                } else {
                    let view = self.read_view(world, handle)?;
                    let unchanged = held
                        .as_deref()
                        .zip(view.as_ref())
                        .and_then(|(held, view)| held.unchanged(handle, view));
                    match unchanged {
                        Some((revision, content_revision)) => {
                            (view, revision, Some(content_revision))
                        }
                        None => (view, None, None),
                    }
                };
            let at = if let Some(view) = view {
                let at = index_of(views.len())?;
                let revision =
                    reused_revision.unwrap_or_else(|| world.graphics.next_renderer_revision());
                let content_revision = reused_content_revision.unwrap_or(revision);
                views.push(view);
                revisions.push(revision);
                content_revisions.push(content_revision);
                Some(at)
            } else {
                None
            };
            self.indices.insert(handle, at);
            indices.extend(at);
        }
        Ok(indices)
    }

    pub(super) fn read_view(
        &mut self,
        world: &mut World,
        handle: ComponentHandle,
    ) -> Result<Option<RendererView>, WorldError> {
        #[cfg(test)]
        renderers::VIEW_READS.with(|reads| reads.set(reads.get() + 1));
        let Ok(component) = world.component(handle) else {
            return Ok(None);
        };
        match &component.desc {
            ComponentDesc::MeshRenderer(renderer) => {
                let Some(mesh) = world.renderer_mesh(component.object, renderer) else {
                    return Ok(None);
                };
                let Some(placement) = self.placement.mesh(world, component.object, renderer)?
                else {
                    self.listing.skinned_not_drawn += 1;
                    return Ok(None);
                };
                let layer = u32::from(world.object_layer(component.object)?);
                renderer_view(
                    (handle, renderer),
                    (&mut self.placement, placement),
                    (mesh, layer),
                    component.object,
                    world,
                )
                .map(Some)
            }
            ComponentDesc::Sprite(renderer) => {
                if world.lifetime.components.contains(&handle)
                    || renderer.authored_sprite().is_none()
                {
                    return Ok(None);
                }
                let placement = self.placement.object(world, component.object)?;
                let layer = world.object_layer(component.object)?;
                let renderer = renderer.clone();
                let Some(sprite) = renderer.authored_sprite() else {
                    return Ok(None);
                };
                let at = (&mut self.placement, placement);
                sprite_view::view(world, handle, layer, &renderer, sprite, at).map(Some)
            }
            #[cfg(feature = "ui")]
            ComponentDesc::CanvasRenderer(renderer) => {
                match self.placement.canvas_view(world, component, renderer) {
                    Err(WorldError::Ui(crate::UiError::UnsupportedWorldClip)) => {
                        self.listing.unsupported_clips += 1;
                        Ok(None)
                    }
                    other => other,
                }
            }
            _ => Ok(None),
        }
    }
}
