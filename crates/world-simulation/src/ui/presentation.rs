//! Detached screen-space draws from the world's UI extraction.
use super::contribution::UiRenderPlan;
pub use super::distance::{UiDistanceMode, UiDistanceStyle, validate_distance_mapping};
pub use super::layers::{UiLayers, UiRefused, UiRun, UiSpan};
pub use super::material::UiMaterial;
use super::{UiExtraUv, UiStreamFrame, UiStreamFrameKey, UiStreamImageId, UiTexture};
use crate::presentation::CoverageTexture;
use crate::{ComponentHandle, ObjectHandle};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UiDrawKind {
    Graphic,
    Text,
    /// The first quad of a rectangular blur; captures the display at this painter position.
    BackBuffer(UiBlur),
    /// Further nine-slice mask quads sampling the same capture.
    BackBufferSlice,
    /// A validated immutable frame snapshot owned by `UiPresentation::streams`.
    StreamImage(UiStreamFrameKey),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiBlur {
    pub radius_px: f32,
    pub scale: glam::Vec2,
}

impl UiBlur {
    pub fn validate(self) -> Result<(), super::UiError> {
        if !self.scale.is_finite() || self.scale.min_element() <= 0. {
            return Err(super::UiError::InvalidImage);
        }
        let max = (300. * self.scale.x).round();
        let min = (10. * self.scale.x).round().max(1.);
        if !max.is_finite() || !(min..=max).contains(&self.radius_px) {
            return Err(super::UiError::InvalidBlurRadius);
        }
        Ok(())
    }
}

/// Placement data inherited from a root Screen Space - Camera canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasCamera {
    pub camera: ComponentHandle,
    pub layer: u8,
    /// World units of the canvas plane per viewport pixel: `2 * orthographic size / viewport
    /// height`, the unit the canvas root's drawn scale is built from.
    pub world_per_pixel: f32,
}

impl CanvasCamera {
    /// A camera canvas plane has a positive, finite size per pixel.
    pub fn validate(self) -> Result<(), super::UiError> {
        if self.world_per_pixel.is_finite() && self.world_per_pixel > 0. {
            Ok(())
        } else {
            Err(super::UiError::InvalidCamera)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiDraw {
    /// The root screen-space camera canvas's detached camera identity, if assigned.
    pub canvas_camera: Option<CanvasCamera>,
    pub kind: UiDrawKind,
    /// Compare corners' non-reversed 0..1 raster depth with the retained scene.
    pub depth_test: bool,
    /// Some for triangle lists: first three corners and per-vertex, top-row-origin UVs.
    pub triangle_uv: Option<[[f32; 2]; 3]>,
    /// Lower-left viewport pixels, in bottom-left, bottom-right, top-right, top-left order.
    pub corners: [[f32; 3]; 4],
    pub uv_rect: [f32; 4],
    pub color: [f32; 4],
    /// Linear blend from source colour to its Rec. 709 luminance, in 0..=1.
    pub desaturation: f32,
    /// Positive finite exponent applied to the unpremultiplied RGB colour.
    pub gamma: f32,
    /// The extra texture coordinates the game set at each corner, in the order of `corners`
    /// (a triangle repeats its third corner). Zero for text and for meshes that set none.
    pub extra_uv: [UiExtraUv; 4],
    /// None samples coverage unchanged; Some interprets the shared atlas as signed distance.
    pub distance_field: Option<UiDistanceStyle>,
    /// Optional linear straight-alpha multipliers in BL/BR/TR/TL order; None is white.
    /// Triangles use the first three colours. Every channel must be finite and in 0..=1.
    pub corner_colors: Option<[[f32; 4]; 4]>,
    /// A graphic's image or render texture, or a key in `UiPresentation::coverage` for text.
    pub texture: Option<UiTexture>,
    /// The game's own material of a graphic, or none for the engine's look and for all text.
    pub material: Option<UiMaterial>,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    pub hierarchy_order: usize,
    /// When this draw is a mask pop, the mask's own hierarchy order, which breaks ties
    /// between pops that end at the same descendant (inner before outer). None for every
    /// other draw.
    pub pop_of: Option<usize>,
    pub clip_rect: [u32; 4],
}

impl UiDraw {
    /// A text draw names coverage and a graphic draw an image or render texture. A distance field
    /// needs a text draw over coverage without triangle UVs.
    pub fn validate(&self) -> Result<(), super::UiError> {
        if !(0.0..=1.0).contains(&self.desaturation) {
            return Err(super::UiError::InvalidDesaturation);
        }
        if !self.gamma.is_finite() || self.gamma <= 0.0 {
            return Err(super::UiError::InvalidGamma);
        }
        self.validate_stream_rules()?;
        self.validate_back_buffer_rules()?;
        self.validate_texture_pairing()?;
        self.validate_distance_field()
    }

    fn validate_stream_rules(&self) -> Result<(), super::UiError> {
        if matches!(self.kind, UiDrawKind::StreamImage(_))
            && (self.texture.is_some()
                || self.material.is_some()
                || self.canvas_camera.is_some()
                || self.triangle_uv.is_some()
                || self.depth_test
                || self.distance_field.is_some())
        {
            return Err(super::UiError::InvalidImage);
        }
        Ok(())
    }

    fn validate_back_buffer_rules(&self) -> Result<(), super::UiError> {
        if let UiDrawKind::BackBuffer(blur) = self.kind {
            blur.validate()?;
        }
        if matches!(
            self.kind,
            UiDrawKind::BackBuffer(_) | UiDrawKind::BackBufferSlice
        ) && (self.depth_test || self.material.is_some() || self.triangle_uv.is_some())
        {
            return Err(super::UiError::InvalidImage);
        }
        if let Some(owner) = self.canvas_camera {
            owner.validate()?;
        }
        Ok(())
    }

    fn validate_texture_pairing(&self) -> Result<(), super::UiError> {
        let paired = matches!(
            (self.kind, self.texture),
            (_, None)
                | (UiDrawKind::Text, Some(UiTexture::Coverage(_)))
                | (
                    UiDrawKind::BackBuffer(_) | UiDrawKind::BackBufferSlice,
                    Some(UiTexture::Image(_))
                )
                | (
                    UiDrawKind::Graphic,
                    Some(UiTexture::Image(_) | UiTexture::Target(_))
                )
        );
        if paired {
            Ok(())
        } else {
            Err(super::UiError::InvalidTextEffect)
        }
    }

    fn validate_distance_field(&self) -> Result<(), super::UiError> {
        let Some(style) = self.distance_field else {
            return Ok(());
        };
        style.validate()?;
        let coverage = matches!(self.texture, Some(UiTexture::Coverage(_)));
        if self.kind != UiDrawKind::Text || !coverage || self.triangle_uv.is_some() {
            return Err(super::UiError::InvalidTextEffect);
        }
        validate_distance_mapping(self.corners, self.uv_rect)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiPresentation {
    pub draws: Vec<UiDraw>,
    pub coverage: BTreeMap<u64, CoverageTexture>,
    pub streams: BTreeMap<UiStreamImageId, UiStreamFrame>,
    /// The shader name of each material a draw names. The ABI carries material identities only,
    /// so the host that reads the draws looks the names up; a plan built in process has none.
    pub shaders: BTreeMap<UiMaterial, String>,
}

type CanvasCameras = BTreeMap<ObjectHandle, CanvasCamera>;

impl UiPresentation {
    pub fn validate_streams(&self) -> Result<(), super::UiError> {
        let mut referenced = std::collections::BTreeSet::new();
        for draw in &self.draws {
            let UiDrawKind::StreamImage(key) = draw.kind else {
                continue;
            };
            draw.validate()?;
            let frame = self
                .streams
                .get(&key.id)
                .ok_or(super::UiError::MissingStreamFrame)?;
            if frame.key() != key {
                return Err(super::UiError::MissingStreamFrame);
            }
            referenced.insert(key.id);
        }
        if referenced.len() != self.streams.len() {
            return Err(super::UiError::MissingStreamFrame);
        }
        Ok(())
    }

    /// Adds a detached contribution, remapping text coverage identities without changing
    /// graphic image identities. Vertex limits apply to the combined frame, atomically.
    pub fn append(&mut self, mut other: Self) -> Result<(), super::UiError> {
        self.validate_streams()?;
        other.validate_streams()?;
        check_stream_conflicts(self, &other)?;
        check_vertex_limit(self, &other)?;
        let offset = coverage_offset(self, &other)?;
        remap_coverage(&mut other, offset)?;
        self.coverage.extend(
            other
                .coverage
                .into_iter()
                .map(|(id, texture)| (id + offset, texture)),
        );
        self.streams.extend(other.streams);
        self.shaders.extend(other.shaders);
        self.draws.extend(other.draws);
        Ok(())
    }

    /// Preserves pixel coordinates, clipping and `RectLayout::draw_order()` before the live
    /// 2D path converts UI to world-space sprite quads. World-space canvases stay on that path.
    pub fn from_plan(plan: &UiRenderPlan) -> Self {
        let mut result = Self::default();
        let cameras: BTreeMap<_, _> = plan
            .layout
            .rects
            .iter()
            .filter_map(|rect| Some((rect.object, rect.canvas_camera?)))
            .collect();
        result.append_graphics(plan, &cameras);
        result.append_text(plan, &cameras);
        result.draws.sort_by_key(|draw| {
            super::contribution::sort_key(
                draw.sorting_layer,
                draw.sorting_order,
                draw.hierarchy_order,
                draw.kind == UiDrawKind::Text,
                draw.pop_of,
            )
        });
        result
    }

    fn append_graphics(&mut self, plan: &UiRenderPlan, cameras: &CanvasCameras) {
        for contribution in &plan.graphics {
            let graphic = &contribution.graphic;
            if !graphic.overlay {
                continue;
            }
            let canvas_camera = cameras.get(&graphic.object).copied();
            for triangle in &graphic.triangles {
                let [a, b, c] = *triangle;
                let (color, corner_colors) = split_colors([a.color, b.color, c.color, c.color]);
                self.draws.push(UiDraw {
                    canvas_camera,
                    kind: UiDrawKind::Graphic,
                    depth_test: false,
                    corner_colors,
                    distance_field: None,
                    triangle_uv: Some(triangle.map(|v| [v.uv[0], 1. - v.uv[1]])),
                    corners: [a.position, b.position, c.position, c.position],
                    uv_rect: [0.; 4],
                    color,
                    desaturation: 0.,
                    gamma: 1.0,
                    extra_uv: [a.extra_uv, b.extra_uv, c.extra_uv, c.extra_uv],
                    texture: graphic.texture,
                    material: graphic.material,
                    sorting_layer: graphic.sorting_layer,
                    sorting_order: graphic.sorting_order,
                    hierarchy_order: contribution.hierarchy_order,
                    pop_of: contribution.pop_of,
                    clip_rect: contribution.clip_rect,
                });
            }
            for quad in &graphic.quads {
                let (color, corner_colors) = split_colors(quad.colors);
                self.draws.push(UiDraw {
                    canvas_camera,
                    kind: UiDrawKind::Graphic,
                    depth_test: false,
                    corner_colors,
                    distance_field: None,
                    triangle_uv: None,
                    corners: quad.corners,
                    uv_rect: quad.uv_rect,
                    color,
                    desaturation: 0.,
                    gamma: 1.0,
                    extra_uv: quad.extra_uv,
                    texture: graphic.texture,
                    material: graphic.material,
                    sorting_layer: graphic.sorting_layer,
                    sorting_order: graphic.sorting_order,
                    hierarchy_order: contribution.hierarchy_order,
                    pop_of: contribution.pop_of,
                    clip_rect: contribution.clip_rect,
                });
            }
        }
    }

    fn append_text(&mut self, plan: &UiRenderPlan, cameras: &CanvasCameras) {
        for (index, text) in plan.texts.iter().enumerate().filter(|(_, t)| t.overlay) {
            let identity = index as u64;
            if let Some(texture) = &text.texture {
                self.coverage.insert(identity, texture.clone());
            }
            for glyph in &text.quads {
                let uv = glyph.uv;
                self.draws.push(UiDraw {
                    canvas_camera: cameras.get(&text.object).copied(),
                    kind: UiDrawKind::Text,
                    depth_test: false,
                    corner_colors: None,
                    distance_field: None,
                    triangle_uv: None,
                    corners: glyph.corners,
                    uv_rect: [uv[0][0], uv[2][1], uv[2][0], uv[0][1]],
                    color: std::array::from_fn(|i| text.color[i] * glyph.color[i]),
                    desaturation: 0.,
                    gamma: 1.0,
                    extra_uv: [UiExtraUv::default(); 4],
                    texture: text.texture.as_ref().map(|_| UiTexture::Coverage(identity)),
                    material: None,
                    sorting_layer: text.sorting_layer,
                    sorting_order: text.sorting_order,
                    hierarchy_order: text.hierarchy_order,
                    pop_of: None,
                    clip_rect: text.clip_rect,
                });
            }
        }
    }
}

fn check_stream_conflicts(
    current: &UiPresentation,
    incoming: &UiPresentation,
) -> Result<(), super::UiError> {
    for (id, frame) in &incoming.streams {
        if current
            .streams
            .get(id)
            .is_some_and(|existing| existing != frame)
        {
            return Err(super::UiError::ConflictingStreamFrame);
        }
    }
    Ok(())
}

fn check_vertex_limit(
    current: &UiPresentation,
    incoming: &UiPresentation,
) -> Result<(), super::UiError> {
    let vertices: usize = current
        .draws
        .iter()
        .chain(&incoming.draws)
        .map(|draw| if draw.triangle_uv.is_some() { 3 } else { 6 })
        .sum();
    if vertices > super::annotations::MAX_ANNOTATION_VERTICES {
        return Err(super::UiError::AnnotationLimit);
    }
    Ok(())
}

fn coverage_offset(
    current: &UiPresentation,
    incoming: &UiPresentation,
) -> Result<u64, super::UiError> {
    if incoming.coverage.is_empty() {
        return Ok(0);
    }
    current
        .coverage
        .last_key_value()
        .map_or(Some(0), |(id, _)| id.checked_add(1))
        .ok_or(super::UiError::AtlasLimit)
}

fn remap_coverage(other: &mut UiPresentation, offset: u64) -> Result<(), super::UiError> {
    if other
        .coverage
        .keys()
        .any(|id| id.checked_add(offset).is_none())
    {
        return Err(super::UiError::AtlasLimit);
    }
    for draw in &mut other.draws {
        if draw.kind != UiDrawKind::Text {
            continue;
        }
        draw.texture = draw
            .texture
            .map(|texture| match texture {
                UiTexture::Coverage(id) => id
                    .checked_add(offset)
                    .map(UiTexture::Coverage)
                    .ok_or(super::UiError::AtlasLimit),
                other => Ok(other),
            })
            .transpose()?;
    }
    Ok(())
}

/// Splits four corner colours into a draw's `color` and `corner_colors`. Uniform colours
/// stay as one `color` with `corner_colors` unset. Otherwise `color` holds the per-channel
/// maximum and each corner colour is a multiplier of it, 1 where the maximum is 0.
fn split_colors(colors: [[f32; 4]; 4]) -> ([f32; 4], Option<[[f32; 4]; 4]>) {
    if colors
        .iter()
        .all(|color| color.map(f32::to_bits) == colors[0].map(f32::to_bits))
    {
        return (colors[0], None);
    }
    let maximum = std::array::from_fn(|channel| {
        colors
            .iter()
            .map(|color| color[channel])
            .fold(f32::NEG_INFINITY, f32::max)
    });
    let multipliers = colors.map(|color| {
        std::array::from_fn(|channel| {
            if maximum[channel] == 0. {
                1.
            } else {
                color[channel] / maximum[channel]
            }
        })
    });
    (maximum, Some(multipliers))
}
