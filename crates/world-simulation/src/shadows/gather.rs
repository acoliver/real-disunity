use crate::presentation::{SpriteRenderer, sprite_corners};
use crate::{ComponentDesc, ComponentHandle, ObjectHandle, RendererKind, World, WorldError};
use glam::{Mat4, Vec3};

#[derive(Clone, Copy, Debug)]
pub struct LocalBounds {
    pub center: Vec3,
    pub extents: Vec3,
}

/// Mesh selection and renderer settings that the managed component still owns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CasterSource {
    pub renderer: ComponentHandle,
    pub filter: Option<ComponentHandle>,
    pub skin_mesh: u64,
    pub skin_bounds: Option<LocalBounds>,
    pub sprite_mode: u32,
}

#[derive(Clone, Copy)]
pub(super) enum Shape<'a> {
    Mesh(LocalBounds),
    Sprite(&'a SpriteRenderer),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShapeKey {
    Mesh { center: [u32; 3], extents: [u32; 3] },
    Sprite { edges: Option<[u32; 4]>, flips: u8 },
}

impl Shape<'_> {
    pub(super) fn key(self) -> ShapeKey {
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

    pub(super) fn world_box(self, world: &World, owner: ObjectHandle) -> Option<(Vec3, Vec3)> {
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

impl PartialEq for LocalBounds {
    fn eq(&self, other: &Self) -> bool {
        Shape::Mesh(*self).key() == Shape::Mesh(*other).key()
    }
}

impl World {
    /// Update the local bounds of a mesh named by its instance id, independent of triangle uploads.
    pub fn set_shadow_mesh_bounds(&mut self, mesh: u64, bounds: LocalBounds) {
        if self.shadow_mesh_bounds.insert(mesh, bounds) != Some(bounds) {
            self.shadow_roster.note_mesh(mesh);
        }
    }

    /// A stale renderer or an ineligible renderer has no caster record. The shadow query applies
    /// mode and layer filtering later, so a renderer with shadow casting off still has a record.
    pub fn gather_shadow_caster(&self, source: CasterSource) -> Option<super::ShadowCaster> {
        self.shadow_caster(source, |owner, shape| shape.world_box(self, owner))
    }

    pub(super) fn shadow_caster(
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
        let mesh = self.caster_mesh(source, owner, kind)?;
        self.shadow_mesh_bounds.get(&mesh).map(|stored| {
            if kind == RendererKind::Skinned {
                source.skin_bounds.unwrap_or(*stored)
            } else {
                *stored
            }
        })
    }

    pub(super) fn selected_shadow_mesh(&self, source: CasterSource) -> Option<u64> {
        let component = self.component(source.renderer).ok()?;
        let ComponentDesc::MeshRenderer(renderer) = &component.desc else {
            return None;
        };
        self.caster_mesh(source, component.object, renderer.kind)
    }

    fn caster_mesh(
        &self,
        source: CasterSource,
        owner: ObjectHandle,
        kind: RendererKind,
    ) -> Option<u64> {
        Some(match kind {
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
            RendererKind::Skinned | RendererKind::Particle if source.skin_mesh != 0 => {
                source.skin_mesh
            }
            RendererKind::Skinned | RendererKind::Particle => return None,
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
    let [first, second, third, fourth] =
        sprite_corners(sprite, matrix, renderer.flip_x, renderer.flip_y);
    let first = Vec3::from_array(first);
    [second, third, fourth]
        .into_iter()
        .map(Vec3::from_array)
        .fold((first, first), |(min, max), point| {
            (min.min(point), max.max(point))
        })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    pub(super) static CASTER_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Changed objects whose subtrees a sync walked looking for casters.
    pub(super) static ROOT_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static BOX_UPDATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
