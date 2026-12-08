use crate::presentation::{SpriteRenderer, sprite_corners};
use crate::presentation_revisions::{
    PresentationChanges, PresentationCursor, PresentationKind, PresentationKinds,
};
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, RendererKind, World, WorldError};
use glam::{Mat4, Vec3};

#[derive(Clone, Copy, Debug)]
pub struct LocalBounds {
    pub center: Vec3,
    pub extents: Vec3,
}

/// Mesh selection and renderer settings that the managed component still owns.
#[derive(Clone, Copy, Debug)]
pub struct CasterSource {
    pub renderer: ComponentHandle,
    pub filter: Option<ComponentHandle>,
    pub skin_mesh: u64,
    pub skin_bounds: Option<LocalBounds>,
    pub sprite_mode: u32,
}

#[derive(Clone, Copy)]
enum Shape<'a> {
    Mesh(LocalBounds),
    Sprite(&'a SpriteRenderer),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShapeKey {
    Mesh { center: [u32; 3], extents: [u32; 3] },
    Sprite { edges: Option<[u32; 4]>, flips: u8 },
}

impl Shape<'_> {
    fn key(self) -> ShapeKey {
        match self {
            Self::Mesh(bounds) => ShapeKey::Mesh {
                center: bounds.center.to_array().map(f32::to_bits),
                extents: bounds.extents.to_array().map(f32::to_bits),
            },
            Self::Sprite(renderer) => ShapeKey::Sprite {
                edges: renderer
                    .sprite
                    .map(|sprite| sprite.bounds().map(f32::to_bits)),
                flips: u8::from(renderer.flip_x) | (u8::from(renderer.flip_y) << 1),
            },
        }
    }

    fn world_box(self, world: &World, owner: ObjectHandle) -> Option<(Vec3, Vec3)> {
        world.active_in_hierarchy(owner).ok()?.then_some(())?;
        let matrix = world.world_matrix(owner).ok()?;
        #[cfg(test)]
        BOX_UPDATES.with(|count| count.set(count.get() + 1));
        let (min, max) = match self {
            Self::Mesh(local) => local.world_box(matrix),
            Self::Sprite(renderer) => sprite_box(renderer, matrix),
        };
        // Match the managed comparison of a Bounds size to Vector3.zero.
        if (max - min).length_squared() < 1e-10 {
            return None;
        }
        Some((min, max))
    }
}

#[derive(Clone, Copy)]
struct CachedBox {
    generation: u32,
    shape: ShapeKey,
    bounds: Option<(Vec3, Vec3)>,
}

#[derive(Clone, Default)]
pub(crate) struct ShadowBoxes {
    cursor: PresentationCursor,
    // One row per component slot, allocated up to the highest caster slot used.
    renderers: Vec<Option<CachedBox>>,
}

impl ShadowBoxes {
    fn sync(&mut self, world: &World) {
        if self.cursor.0 == world.next_presentation_change {
            return;
        }
        match world.changes_since(self.cursor, PresentationKinds::ALL) {
            PresentationChanges::FullResync { cursor } => {
                self.renderers.clear();
                self.cursor = cursor;
            }
            PresentationChanges::Changes { cursor, changes } => {
                let roots: Vec<_> = changes
                    .into_iter()
                    .filter(|change| {
                        !change.deleted
                            && matches!(
                                change.kind,
                                PresentationKind::Hierarchy
                                    | PresentationKind::Activity
                                    | PresentationKind::Transform
                            )
                    })
                    .map(|change| change.object)
                    .collect();
                for owner in world.descendants(&roots).into_iter().chain(roots) {
                    self.invalidate_owner(world, owner);
                }
                self.cursor = cursor;
            }
        }
    }

    fn invalidate_owner(&mut self, world: &World, owner: ObjectHandle) {
        if let Ok(object) = world.live_object(owner) {
            for handle in &object.components {
                if let Some(row) = self.renderers.get_mut(handle.0.slot as usize) {
                    *row = None;
                }
            }
        }
    }

    fn bounds(
        &mut self,
        world: &World,
        owner: ObjectHandle,
        renderer: ComponentHandle,
        shape: Shape<'_>,
    ) -> Option<(Vec3, Vec3)> {
        let index = renderer.0.slot as usize;
        if self.renderers.len() <= index {
            self.renderers.resize(index + 1, None);
        }
        #[cfg(test)]
        BOX_CACHE_LOOKUPS.with(|count| count.set(count.get() + 1));
        let cached = &mut self.renderers[index];
        let generation = renderer.0.generation;
        let key = shape.key();
        // The shape can change outside the presentation ledger. A retired renderer's slot
        // can also be reused for a different owner, which must not inherit its old box.
        if let Some(entry) = cached
            && entry.generation == generation
            && entry.shape == key
        {
            return entry.bounds;
        }
        let bounds = shape.world_box(world, owner);
        *cached = Some(CachedBox {
            generation,
            shape: key,
            bounds,
        });
        bounds
    }
}

impl World {
    /// Update the local bounds of a mesh named by its instance id, independent of triangle uploads.
    pub fn set_shadow_mesh_bounds(&mut self, mesh: u64, bounds: LocalBounds) {
        self.shadow_mesh_bounds.insert(mesh, bounds);
    }

    /// A stale renderer or an ineligible renderer has no caster record. The shadow query applies
    /// mode and layer filtering later, so a renderer with shadow casting off still has a record.
    pub fn gather_shadow_caster(&self, source: CasterSource) -> Option<super::ShadowCaster> {
        self.shadow_caster(source, |owner, shape| shape.world_box(self, owner))
    }

    /// Visits eligible sources in roster order, preserving their caller-provided identities.
    pub fn visit_shadow_casters<T>(
        &mut self,
        sources: impl Iterator<Item = (T, CasterSource)>,
        mut visit: impl FnMut(T, super::ShadowCaster),
    ) {
        if self.staging.is_some() {
            // Pending events are invisible to the ledger and may be discarded on rollback.
            for (id, source) in sources {
                if let Some(caster) = self.gather_shadow_caster(source) {
                    visit(id, caster);
                }
            }
            return;
        }
        let mut cache = std::mem::take(&mut self.shadow_boxes);
        cache.sync(self);
        for (id, source) in sources {
            if let Some(caster) = self.shadow_caster(source, |owner, shape| {
                cache.bounds(self, owner, source.renderer, shape)
            }) {
                visit(id, caster);
            }
        }
        self.shadow_boxes = cache;
    }

    fn shadow_caster(
        &self,
        source: CasterSource,
        bounds: impl FnOnce(ObjectHandle, Shape<'_>) -> Option<(Vec3, Vec3)>,
    ) -> Option<super::ShadowCaster> {
        let component = self.component(source.renderer).ok()?;
        let owner = component.object;
        let (shape, casting_mode) = match &component.desc {
            ComponentDesc::MeshRenderer(renderer) if renderer.switches.enabled => (
                Shape::Mesh(self.caster_mesh_bounds(source, owner, renderer.kind)?),
                renderer.shadow_casting_mode,
            ),
            ComponentDesc::Sprite(renderer) if renderer.enabled => {
                (Shape::Sprite(renderer), source.sprite_mode)
            }
            _ => return None,
        };
        let (min, max) = bounds(owner, shape)?;
        Some(super::ShadowCaster {
            min,
            max,
            casting_mode,
            layer: self.object_layer(owner).ok()?.into(),
        })
    }

    fn caster_mesh_bounds(
        &self,
        source: CasterSource,
        owner: ObjectHandle,
        kind: RendererKind,
    ) -> Option<LocalBounds> {
        let mesh = match kind {
            RendererKind::Mesh => {
                let filter = self.component(source.filter?).ok()?;
                let ComponentDesc::MeshFilter(filter_desc) = filter.desc else {
                    return None;
                };
                if filter.object != owner {
                    return None;
                }
                filter_desc.mesh
            }
            RendererKind::Skinned if source.skin_mesh != 0 => source.skin_mesh,
            RendererKind::Skinned | RendererKind::Particle => return None,
        };
        self.shadow_mesh_bounds.get(&mesh).map(|stored| {
            if kind == RendererKind::Skinned {
                source.skin_bounds.unwrap_or(*stored)
            } else {
                *stored
            }
        })
    }

    pub fn sprite_world_box(
        &self,
        owner: ObjectHandle,
        renderer: &SpriteRenderer,
    ) -> Result<(Vec3, Vec3), WorldError> {
        Ok(sprite_box(renderer, self.world_matrix(owner)?))
    }
}

impl LocalBounds {
    fn world_box(self, matrix: Mat4) -> (Vec3, Vec3) {
        let center = matrix.transform_point3(self.center);
        let extents = self.extents.abs();
        let radius = matrix.x_axis.truncate().abs() * extents.x
            + matrix.y_axis.truncate().abs() * extents.y
            + matrix.z_axis.truncate().abs() * extents.z;
        (center - radius, center + radius)
    }
}

fn sprite_box(renderer: &SpriteRenderer, matrix: Mat4) -> (Vec3, Vec3) {
    let origin = matrix.w_axis.truncate();
    let Some(sprite) = renderer.sprite else {
        return (origin, origin);
    };
    let mut points = sprite_corners(sprite, matrix, renderer.flip_x, renderer.flip_y)
        .into_iter()
        .map(Vec3::from_array);
    let first = points.next().expect("four corners");
    points.fold((first, first), |(min, max), p| (min.min(p), max.max(p)))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    static BOX_CACHE_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BOX_UPDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
