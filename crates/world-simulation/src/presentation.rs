//! Typed native presentation state. Textures are immutable content identities.
use crate::{ComponentError, WorldError};
use glam::{Mat4, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sprite {
    /// Zero requests a fresh identity when registered in a world.
    pub identity: u64,
    pub texture: u64,
    /// Pixel rectangle in bottom-left texture coordinates.
    pub rect: [f32; 4],
    pub pivot: [f32; 2],
    pub pixels_per_unit: f32,
    pub texture_size: [u32; 2],
    /// Placement for authored lists; the stock path uses `rect` as before.
    pub placement: SpritePlacement,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SpritePlacement {
    #[default]
    FullRect,
    /// Original pixel size and the texture rect’s offset within it.
    Trimmed {
        size: [f32; 2],
        offset: [f32; 2],
    },
    Unsupported,
}

impl Sprite {
    /// Registers immutable content before sharing it between native renderers.
    pub fn register(mut self) -> Result<Self, WorldError> {
        self.validate()?;
        if self.identity == 0 {
            self.identity = allocate_sprite_identity()?;
        }
        Ok(self)
    }

    pub fn bounds(self) -> [f32; 4] {
        let [_, _, width, height] = self.rect;
        let [px, py] = self.pivot;
        [
            -px * width / self.pixels_per_unit,
            -py * height / self.pixels_per_unit,
            (1. - px) * width / self.pixels_per_unit,
            (1. - py) * height / self.pixels_per_unit,
        ]
    }
    pub fn validate(self) -> Result<(), WorldError> {
        let [x, y, w, h] = self.rect;
        if !self.rect.into_iter().chain(self.pivot).all(f32::is_finite)
            || !self.pixels_per_unit.is_finite()
            || self.pixels_per_unit <= 0.
            || x < 0.
            || y < 0.
            || w <= 0.
            || h <= 0.
            || self.texture_size.contains(&0)
            || f64::from(x) + f64::from(w) > f64::from(self.texture_size[0])
            || f64::from(y) + f64::from(h) > f64::from(self.texture_size[1])
        {
            return Err(invalid());
        }
        if let SpritePlacement::Trimmed { size, offset } = self.placement
            && (!size.into_iter().all(|v| v.is_finite() && v > 0.)
                || !offset.into_iter().all(f32::is_finite))
        {
            return Err(invalid());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct SpriteRenderer {
    pub lighting: SpriteLighting,
    pub enabled: bool,
    pub sprite: Option<Sprite>,
    /// Linear straight-alpha tint.
    pub color: [f32; 4],
    pub flip_x: bool,
    pub flip_y: bool,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    pub material: Option<crate::graphics::MaterialId>,
    pub rendering_layer_mask: u32,
    pub draw_mode: u32,
    pub force_rendering_off: bool,
}
impl Default for SpriteRenderer {
    fn default() -> Self {
        Self {
            lighting: SpriteLighting::Unlit,
            enabled: true,
            sprite: None,
            color: [1.; 4],
            flip_x: false,
            flip_y: false,
            sorting_layer: 0,
            sorting_order: 0,
            material: None,
            rendering_layer_mask: 1,
            draw_mode: 0,
            force_rendering_off: false,
        }
    }
}
impl SpriteRenderer {
    pub(crate) fn shows_in_lists(&self) -> bool {
        self.enabled && !self.force_rendering_off && self.authored_sprite().is_some()
    }

    pub(crate) fn authored_sprite(&self) -> Option<Sprite> {
        self.sprite.filter(|sprite| {
            self.draw_mode == 0 && sprite.placement != SpritePlacement::Unsupported
        })
    }

    pub(crate) fn validate(&self) -> Result<(), WorldError> {
        color(self.color)?;
        if self.draw_mode > 2 {
            return Err(invalid());
        }
        if let Some(sprite) = self.sprite {
            sprite.validate()?;
        }
        Ok(())
    }
}
pub fn sprite_corners(sprite: Sprite, matrix: Mat4, flip_x: bool, flip_y: bool) -> [[f32; 3]; 4] {
    let [left, bottom, right, top] = sprite.bounds();
    let sx = if flip_x { -1. } else { 1. };
    let sy = if flip_y { -1. } else { 1. };
    [[left, bottom], [right, bottom], [right, top], [left, top]].map(|[x, y]| {
        matrix
            .transform_point3(Vec3::new(x * sx, y * sy, 0.))
            .to_array()
    })
}
fn color(value: [f32; 4]) -> Result<(), WorldError> {
    if value
        .iter()
        .any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
    {
        Err(invalid())
    } else {
        Ok(())
    }
}
fn invalid() -> WorldError {
    WorldError::InvalidComponent(ComponentError::InvalidPresentation)
}

#[cfg(all(test, feature = "ui"))]
#[path = "presentation/camera_cache_tests.rs"]
mod camera_cache_tests;
pub mod extraction;
#[cfg(feature = "ui")]
pub mod frame;
#[cfg(test)]
#[path = "presentation/presented_camera_tests.rs"]
mod presented_camera_tests;
/// Owned linear texels: single-channel coverage/distance bytes or prepared RGBA coverage.
/// Detached UI draws carry the interpretation of their single-channel texture.
#[derive(Clone, Debug, PartialEq)]
pub struct CoverageTexture {
    pub width: u32,
    pub height: u32,
    pub bytes: std::sync::Arc<[u8]>,
}

pub fn allocate_sprite_identity() -> Result<u64, WorldError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| invalid())
}

impl crate::ComponentDesc {
    pub(crate) fn register_presentation(&mut self) -> Result<(), WorldError> {
        match self {
            Self::Sprite(renderer) => {
                renderer.sprite = renderer.sprite.map(Sprite::register).transpose()?;
            }
            Self::Tilemap(map) => map.register_sprites()?,
            _ => {}
        }
        Ok(())
    }
}

pub mod camera;
pub mod camera_data;
pub(crate) mod dirty_owners;
pub mod mesh_objects;
pub(crate) mod sprite_quads;
pub use camera::{Camera, CameraClear, CameraFlags, Projection};
pub mod light;
pub mod light_views;
pub mod lighting;
pub use camera_data::UniversalAdditionalCameraData;
pub use light::{Light, LightBakeType, LightKind, LightSettings, LightShadowMode};
pub use lighting::{GlobalLight2d, Light2dType, SpriteLighting};

impl crate::World {
    pub(crate) fn validate_sprite_material(
        &self,
        desc: &crate::ComponentDesc,
        previous: Option<&crate::ComponentDesc>,
    ) -> Result<(), WorldError> {
        if let crate::ComponentDesc::Sprite(renderer) = desc
            && let Some(material) = renderer.material
            && !matches!(previous, Some(crate::ComponentDesc::Sprite(old)) if old.material == renderer.material)
        {
            self.material(material)?;
        }
        Ok(())
    }
}
