use super::super::UiError;
use glam::{UVec2, Vec2};

/// Physical pixels, top-left origin, positive Y down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiRect {
    pub origin: Vec2,
    pub size: Vec2,
}
impl UiRect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            origin: Vec2::new(x, y),
            size: Vec2::new(width, height),
        }
    }
    pub(super) fn validate(self) -> Result<(), UiError> {
        if !self.origin.is_finite()
            || !self.size.is_finite()
            || self.size.min_element() < 0.
            || !(self.origin + self.size).is_finite()
        {
            return Err(UiError::InvalidRect);
        }
        Ok(())
    }
    pub(super) fn empty(self) -> bool {
        self.size.min_element() == 0.
    }
    pub(super) fn intersect(self, other: Self) -> Self {
        let origin = self.origin.max(other.origin);
        let end = (self.origin + self.size).min(other.origin + other.size);
        Self {
            origin,
            size: (end - origin).max(Vec2::ZERO),
        }
    }
    pub(super) fn points(self) -> [Vec2; 4] {
        let end = self.origin + self.size;
        [
            Vec2::new(self.origin.x, end.y),
            end,
            Vec2::new(end.x, self.origin.y),
            self.origin,
        ]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiInsets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// Immutable caller-owned image generation, resolved by the overlay's image map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UiImageId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiImage {
    pub id: UiImageId,
    pub size: UVec2,
}
pub enum UiImageSource<'a> {
    Static(UiImage),
    Stream(&'a super::super::UiStreamFrame),
}

impl From<UiImage> for UiImageSource<'_> {
    fn from(image: UiImage) -> Self {
        Self::Static(image)
    }
}

impl<'a> From<&'a super::super::UiStreamFrame> for UiImageSource<'a> {
    fn from(frame: &'a super::super::UiStreamFrame) -> Self {
        Self::Stream(frame)
    }
}

impl UiImageSource<'_> {
    pub(super) fn size(&self) -> UVec2 {
        match self {
            Self::Static(image) => image.size,
            Self::Stream(frame) => frame.size(),
        }
    }

    pub(super) fn source(&self, source: Option<UiRect>) -> Result<UiRect, UiError> {
        let size = self.size();
        let extent = size.as_vec2();
        let source = source.unwrap_or(UiRect {
            origin: Vec2::ZERO,
            size: extent,
        });
        source.validate().map_err(|_| UiError::InvalidImage)?;
        if size.min_element() == 0
            || source.empty()
            || source.origin.min_element() < 0.
            || (source.origin + source.size).cmpgt(extent).any()
        {
            return Err(UiError::InvalidImage);
        }
        Ok(source)
    }
}

impl UiImage {
    pub fn new(id: UiImageId, size: UVec2) -> Result<Self, UiError> {
        if size.min_element() == 0 {
            return Err(UiError::InvalidImage);
        }
        Ok(Self { id, size })
    }
    pub(super) fn source(self, source: Option<UiRect>) -> Result<UiRect, UiError> {
        UiImageSource::Static(self).source(source)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiFlip {
    #[default]
    None,
    X,
    Y,
    XY,
}
impl UiFlip {
    pub(super) fn x(self) -> bool {
        matches!(self, Self::X | Self::XY)
    }
    pub(super) fn y(self) -> bool {
        matches!(self, Self::Y | Self::XY)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiImageOptions {
    pub source: Option<UiRect>,
    /// Blend from source colour to Rec. 709 luminance, in 0..=1.
    pub desaturation: f32,
    /// Positive finite RGB exponent applied after tint and desaturation; 1 leaves colour unchanged.
    pub gamma: f32,
    /// Linear RGBA in destination BL/BR/TR/TL order. Flips only affect sampling.
    pub colors: [[f32; 4]; 4],
    pub flip: UiFlip,
    /// Clockwise radians in screen space.
    pub rotation_radians: f32,
    pub pivot: Vec2,
}
impl Default for UiImageOptions {
    fn default() -> Self {
        Self {
            source: None,
            desaturation: 0.,
            gamma: 1.0,
            colors: [[1.; 4]; 4],
            flip: UiFlip::None,
            rotation_radians: 0.,
            pivot: Vec2::splat(0.5),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiBorder {
    /// Inward X/Y thickness, clamped to half the destination dimensions.
    pub width: Vec2,
    pub color: [f32; 4],
    pub fill: Option<[f32; 4]>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiSliceMode {
    #[default]
    Stretch,
    Tile,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UiSliceCenter {
    #[default]
    Draw,
    Omit,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiNineSlice {
    pub source: Option<UiRect>,
    /// Blend from source colour to Rec. 709 luminance, in 0..=1.
    pub desaturation: f32,
    /// Positive finite RGB exponent applied after tint and desaturation; 1 leaves colour unchanged.
    pub gamma: f32,
    pub insets: UiInsets,
    pub scale: Vec2,
    pub mode: UiSliceMode,
    pub center: UiSliceCenter,
    pub color: [f32; 4],
    pub flip: UiFlip,
}
impl Default for UiNineSlice {
    fn default() -> Self {
        Self {
            source: None,
            desaturation: 0.,
            gamma: 1.0,
            insets: UiInsets::default(),
            scale: Vec2::ONE,
            mode: UiSliceMode::Stretch,
            center: UiSliceCenter::Draw,
            color: [1.; 4],
            flip: UiFlip::None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum UiTextEffect {
    #[default]
    None,
    /// Offset in final screen axes, after stretching and rotation.
    Shadow { color: [f32; 4], offset: Vec2 },
    /// Outward band in physical screen pixels, combined beneath the fill.
    Outline { color: [f32; 4], size: f32 },
    /// Smooth distance falloff in physical screen pixels, combined beneath the fill.
    Glow { color: [f32; 4], size: f32 },
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiTextPlacement {
    pub layout_size: Vec2,
    pub destination: UiRect,
    pub rotation_radians: f32,
    pub pivot: Vec2,
}
impl UiTextPlacement {
    pub fn new(destination: UiRect) -> Self {
        Self {
            layout_size: destination.size,
            destination,
            rotation_radians: 0.,
            pivot: Vec2::splat(0.5),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiColorModifier {
    pub color: [f32; 4],
    pub alpha: f32,
}
impl Default for UiColorModifier {
    fn default() -> Self {
        Self {
            color: [1.; 4],
            alpha: 1.,
        }
    }
}
/// Places every draw submitted under a modifier-stack entry, in physical pixels.
/// Clips pushed under a placement are placed with it; text effects cannot be
/// combined with an `Affine` that changes either axis scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UiPlacement {
    /// `p' = p * scale + offset`; each axis is scaled about the window-local origin.
    /// Both scale components must be finite and positive, and `offset` finite.
    Affine { scale: Vec2, offset: Vec2 },
    /// Drops every draw under this entry. Hidden absorbs nested placements.
    Hidden,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiOrder {
    pub layer: i32,
    pub order: i32,
    pub first_hierarchy: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiDrawLimits {
    /// Includes the root clip/modifier entry.
    pub max_stack_depth: usize,
    pub max_vertices: usize,
    pub max_atlas_pixels: usize,
    pub max_characters: usize,
}
impl Default for UiDrawLimits {
    fn default() -> Self {
        Self {
            max_stack_depth: 64,
            max_vertices: 65_536,
            max_atlas_pixels: 4 * 1024 * 1024,
            max_characters: 4096,
        }
    }
}

/// A display-space blur, optionally composited through an image's alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiBackBuffer {
    /// Mask source in texels. A positive placeholder rectangle is allowed without a mask.
    pub source: UiRect,
    /// Physical-pixel radius, already multiplied by the horizontal UI scale and rounded.
    pub radius_px: f32,
    /// Linear straight-alpha tint.
    pub tint: [f32; 4],
    /// UI scale (1 at authored size), used for mask borders and blur resolution.
    pub scale: Vec2,
    pub insets: UiInsets,
    /// Blend from source colour to Rec. 709 luminance, in 0..=1.
    pub desaturation: f32,
    /// Positive finite RGB exponent applied after tint and desaturation; 1 leaves colour unchanged.
    pub gamma: f32,
}
