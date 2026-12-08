use super::Group;
use std::collections::BTreeSet;

use rustc_hash::{FxHashMap, FxHashSet};

use super::resources::renderer_materials;
use super::{GraphicsSnapshot, RendererBuilder, RendererViews, rebuilt};
use crate::graphics::MaterialId;
use crate::presentation_revisions::{ACTIVITY, ENABLED, HIERARCHY, PresentationChange};
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, PresentationKind, World, WorldError};

#[derive(Clone, PartialEq)]
struct RendererRevisions {
    layout: [u64; 3],
    drawable: u64,
    material_membership: u64,
    sprite_shader: u64,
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
        }
    }
}

#[derive(Clone, Default)]
struct RendererDependencies {
    by_object: FxHashMap<ObjectHandle, Vec<ComponentHandle>>,
}

impl RendererDependencies {
    fn read(world: &World, handles: impl Iterator<Item = ComponentHandle>) -> Self {
        let mut dependencies = Self::default();
        for handle in handles {
            let Ok(component) = world.component(handle) else {
                continue;
            };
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
            let handles = self.by_object.entry(object).or_default();
            if handles.last() == Some(&handle) {
                break;
            }
            handles.push(handle);
            node = world.parent(object).ok().flatten();
        }
    }

    fn dirty_placements(&self, changes: &[PresentationChange]) -> FxHashSet<ComponentHandle> {
        changes
            .iter()
            .filter(|change| {
                matches!(
                    change.kind,
                    PresentationKind::Transform | PresentationKind::Rect
                )
            })
            .filter_map(|change| self.by_object.get(&change.object))
            .flatten()
            .copied()
            .collect()
    }

    fn shape_changed(&self, changes: &[PresentationChange]) -> bool {
        changes.iter().any(|change| {
            change.kind == PresentationKind::Render && self.by_object.contains_key(&change.object)
        })
    }
}

#[derive(Clone)]
pub(super) struct RetainedRenderers {
    handles: Option<Vec<Vec<ComponentHandle>>>,
    revisions: RendererRevisions,
    dependencies: RendererDependencies,
    indices: FxHashMap<ComponentHandle, Option<u32>>,
    views: RendererViews,
    materials: BTreeSet<MaterialId>,
}

impl RetainedRenderers {
    pub(super) fn update(
        cache: &mut Option<Self>,
        world: &mut World,
        handles: &[Vec<ComponentHandle>],
        changes: &[PresentationChange],
    ) -> Result<(), WorldError> {
        let interpolating = world.has_step_poses() && handles.iter().any(|set| !set.is_empty());
        if !interpolating
            && let Some(held) = cache
            && held.can_refresh(world, handles, changes)
            && held.refresh(world, changes)?
        {
            return Ok(());
        }
        *cache = Some(Self::read(world, handles, interpolating)?);
        world.graphics.snapshot_revisions.changed(Group::Renderers);
        rebuilt(world, "renderers");
        Ok(())
    }

    fn read(
        world: &mut World,
        handles: &[Vec<ComponentHandle>],
        interpolating: bool,
    ) -> Result<Self, WorldError> {
        let builder = RendererBuilder::read(world, handles)?;
        let materials = renderer_materials(&builder.listing.views).collect();
        let dependencies = if interpolating {
            RendererDependencies::default()
        } else {
            RendererDependencies::read(world, builder.indices.keys().copied())
        };
        Ok(Self {
            handles: (!interpolating).then(|| handles.to_vec()),
            revisions: RendererRevisions::read(world),
            dependencies,
            indices: builder.indices,
            views: builder.listing,
            materials,
        })
    }

    fn can_refresh(
        &self,
        world: &World,
        handles: &[Vec<ComponentHandle>],
        changes: &[PresentationChange],
    ) -> bool {
        self.handles.as_deref() == Some(handles)
            && self.revisions == RendererRevisions::read(world)
            && !self.dependencies.shape_changed(changes)
    }

    fn refresh(
        &mut self,
        world: &mut World,
        changes: &[PresentationChange],
    ) -> Result<bool, WorldError> {
        let dirty = self.dependencies.dirty_placements(changes);
        if dirty.is_empty() {
            return Ok(true);
        }
        let mut reader = RendererBuilder::new(0);
        for handle in dirty {
            let (Some(index), Some(view)) =
                (self.indices[&handle], reader.read_view(world, handle)?)
            else {
                // Canvas placement can change whether a captured leaf is representable.
                return Ok(false);
            };
            self.views.views.make_mut()[index as usize] = view;
        }
        world.graphics.snapshot_revisions.changed(Group::Renderers);
        rebuilt(world, "renderer entries");
        Ok(true)
    }

    pub(super) fn copy_into(&self, snapshot: &mut GraphicsSnapshot) -> &BTreeSet<MaterialId> {
        self.views.copy_into(snapshot);
        &self.materials
    }
}
