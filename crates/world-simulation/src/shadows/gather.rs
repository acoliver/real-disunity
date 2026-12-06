use crate::presentation::{SpriteRenderer, sprite_corners};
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

impl World {
    /// Update the local bounds of a mesh named by its instance id, independent of triangle uploads.
    pub fn set_shadow_mesh_bounds(&mut self, mesh: u64, bounds: LocalBounds) {
        self.shadow_mesh_bounds.insert(mesh, bounds);
    }

    /// A stale renderer or an ineligible renderer has no caster record. The shadow query applies
    /// mode and layer filtering later, so a renderer with shadow casting off still has a record.
    pub fn gather_shadow_caster(&self, source: CasterSource) -> Option<super::ShadowCaster> {
        let component = self.component(source.renderer).ok()?;
        let owner = component.object;
        let (bounds, casting_mode) = match &component.desc {
            ComponentDesc::MeshRenderer(renderer) if renderer.switches.enabled => {
                let local = self.caster_mesh_bounds(source, owner, renderer.kind)?;
                (
                    local.world_box(self.active_caster_matrix(owner)?),
                    renderer.shadow_casting_mode,
                )
            }
            ComponentDesc::Sprite(renderer) if renderer.enabled => (
                sprite_box(renderer, self.active_caster_matrix(owner)?),
                source.sprite_mode,
            ),
            _ => return None,
        };
        let (min, max) = bounds;
        // Match the managed comparison of a Bounds size to Vector3.zero.
        if (max - min).length_squared() < 1e-10 {
            return None;
        }
        Some(super::ShadowCaster {
            min,
            max,
            casting_mode,
            layer: self.object_layer(owner).ok()?.into(),
        })
    }

    fn active_caster_matrix(&self, owner: ObjectHandle) -> Option<Mat4> {
        self.active_in_hierarchy(owner).ok()?.then_some(())?;
        self.world_matrix(owner).ok()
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
