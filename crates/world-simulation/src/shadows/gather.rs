use crate::presentation::{SpriteRenderer, sprite_corners};
use crate::presentation_revisions::{
    PresentationChanges, PresentationCursor, PresentationKind, PresentationKinds,
};
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, RendererKind, World, WorldError};
use glam::{Mat4, Vec3};
use rustc_hash::FxHashMap;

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
    pose: u64,
    shape: ShapeKey,
    bounds: Option<(Vec3, Vec3)>,
}

#[derive(Clone, Default)]
struct ObjectBoxes {
    pose: u64,
    renderers: FxHashMap<ComponentHandle, CachedBox>,
}

#[derive(Clone, Default)]
pub(crate) struct ShadowBoxes {
    cursor: PresentationCursor,
    objects: FxHashMap<ObjectHandle, ObjectBoxes>,
}

impl ShadowBoxes {
    fn sync(&mut self, world: &World) {
        if self.cursor.0 == world.next_presentation_change {
            return;
        }
        match world.changes_since(self.cursor, PresentationKinds::ALL) {
            PresentationChanges::FullResync { cursor } => {
                self.objects.clear();
                self.cursor = cursor;
            }
            PresentationChanges::Changes { cursor, changes } => {
                let mut roots = Vec::new();
                for change in changes {
                    match change.kind {
                        PresentationKind::Hierarchy if change.deleted => {
                            self.objects.remove(&change.object);
                        }
                        PresentationKind::Render if change.deleted => {
                            // Drop any boxes for retired renderer handles on this owner.
                            self.objects.remove(&change.object);
                        }
                        PresentationKind::Hierarchy
                        | PresentationKind::Activity
                        | PresentationKind::Transform => {
                            roots.push(change.object);
                        }
                        _ => {}
                    }
                }
                for owner in world.descendants(&roots).into_iter().chain(roots) {
                    if let Some(boxes) = self.objects.get_mut(&owner) {
                        boxes.pose = cursor.0;
                    }
                }
                self.cursor = cursor;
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
        let object = self.objects.entry(owner).or_default();
        let key = shape.key();
        // Compare the effective geometry, including bounds written outside the world ledger.
        let entry = object
            .renderers
            .entry(renderer)
            .or_insert_with(|| CachedBox {
                pose: object.pose,
                shape: key,
                bounds: shape.world_box(world, owner),
            });
        if entry.pose != object.pose || entry.shape != key {
            *entry = CachedBox {
                pose: object.pose,
                shape: key,
                bounds: shape.world_box(world, owner),
            };
        }
        entry.bounds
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
    static BOX_UPDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
