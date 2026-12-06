//! Pathless CPU UI contributions for the existing scene compositor.
//! Texture coverage is linear R8; a glyph quad samples it as alpha. Overlay
//! vertices are pixels, other vertices use the native world basis. Rendering
//! and GPU resource lifetimes remain the scene renderer's responsibility.

pub(super) mod clip;
mod glyph;
mod underline;

use super::text_geometry::snap_offset;
use crate::presentation::CoverageTexture as SceneTexture;
use crate::presentation::extraction::{camera_admits, selected_camera};
use crate::ui::group::{effective_alpha, groups_by_object};
use crate::ui::{Canvas, CanvasMode, FontBook, RectLayout, TextLayout, UiError, UiLayout};
use crate::{ComponentDesc, ObjectHandle, World, WorldError};
use glam::Vec2;

#[derive(Clone, Debug, PartialEq)]
pub struct UiGlyphQuad {
    pub link: Option<crate::ui::UiLinkId>,
    /// Bottom-left, bottom-right, top-right, top-left.
    pub corners: [[f32; 3]; 4],
    /// Normalized UVs in matching order; atlas rows start at the top.
    pub uv: [[f32; 2]; 4],
    /// Span tint, multiplied by the contribution tint at presentation.
    pub color: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiTextContribution {
    pub object: ObjectHandle,
    pub canvas: ObjectHandle,
    pub overlay: bool,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    /// The rectangle hierarchy key from `RectLayout::draw_order()`.
    pub hierarchy_order: usize,
    /// Lower-left pixel clip bounds: x, y, width, height.
    pub clip_rect: [u32; 4],
    pub color: [f32; 4],
    pub texture: Option<SceneTexture>,
    pub quads: Vec<UiGlyphQuad>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiGraphicContribution {
    pub link: Option<crate::ui::UiLinkId>,
    pub graphic: crate::ui::UiGraphic,
    pub hierarchy_order: usize,
    /// Lower-left pixel clip bounds: x, y, width, height.
    pub clip_rect: [u32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiRenderPlan {
    pub layout: UiLayout,
    /// Ascending `RectLayout::draw_order()`, shared with pointer hit testing.
    pub texts: Vec<UiTextContribution>,
    pub graphics: Vec<UiGraphicContribution>,
}

pub fn extract_ui(
    world: &World,
    fonts: &FontBook,
    viewport: [u32; 2],
) -> Result<UiRenderPlan, WorldError> {
    extract_ui_layout(
        world,
        fonts,
        world.ui_layout(viewport.into(), &crate::ui::UiLayoutRules::default())?,
    )
}

/// Extract a freshly resolved layout, including caller-owned menu rules and scroll clips.
pub fn extract_ui_layout(
    world: &World,
    fonts: &FontBook,
    layout: UiLayout,
) -> Result<UiRenderPlan, WorldError> {
    extract_ui_layout_with_graphics(world, fonts, layout).map(|(plan, _)| plan)
}

/// Extract detached UI and retain graphics for the legacy quad output.
pub fn extract_ui_layout_with_graphics(
    world: &World,
    fonts: &FontBook,
    layout: UiLayout,
) -> Result<(UiRenderPlan, Vec<crate::ui::UiGraphic>), WorldError> {
    let clip_context = clip::ClipContext::new(world)?;
    let mut texts = Vec::new();
    let mut underlines = Vec::new();
    let mut budget = FrameBudget::default();
    let groups = groups_by_object(world.published_components());
    let camera = selected_camera(world, world.published_components())?.map(|(_, camera)| camera);
    for component in world.published_components() {
        let ComponentDesc::Text(run) = &component.desc else {
            continue;
        };
        if !run.enabled {
            continue;
        }
        let Some(rect) = layout.rect(component.object) else {
            validate_missing_text_layout(world, component.object, clip_context.roots())?;
            continue;
        };
        let canvas = super::text_geometry::canvas(world, rect.canvas);
        let overlay = rect.mode == CanvasMode::ScreenSpaceOverlay;
        if !overlay && !camera_admits(world, camera, component.object)? {
            continue;
        }
        let text = fonts.layout(
            run,
            rect.size.max(Vec2::ZERO),
            crate::ui::GlyphRaster::default(),
        )?;
        budget.add(
            run.text.chars().filter(|c| *c != '\r').count(),
            text.atlas.alpha.len(),
            fonts.limits(),
        )?;
        let mut color = run.color;
        color[3] *= effective_alpha(world, &groups, component.object)?;
        let clip = clip::text_clip(clip::screen_clip(&layout, rect, &clip_context), rect);
        underlines.extend(underline::contributions(
            rect,
            &text,
            snap_offset(&text, rect, canvas),
            run.font_size,
            color,
            clip,
        ));
        let mut text = contribution(rect, &text, overlay, color, canvas);
        text.clip_rect = clip;
        texts.push(text);
    }
    texts.sort_by_key(|t| (t.sorting_layer, t.sorting_order, t.hierarchy_order));
    let extracted_graphics =
        super::graphics::extract_graphics_from_maps(world, &layout, &groups, clip_context.roots())?;
    let mut graphics = graphics(&layout, &clip_context, extracted_graphics.clone());
    graphics.extend(underlines);
    graphics.sort_by_key(|c| {
        (
            c.graphic.sorting_layer,
            c.graphic.sorting_order,
            c.hierarchy_order,
        )
    });
    Ok((
        UiRenderPlan {
            layout,
            texts,
            graphics,
        },
        extracted_graphics,
    ))
}

pub(super) fn contribution(
    rect: &RectLayout,
    text: &TextLayout,
    overlay: bool,
    color: [f32; 4],
    canvas: Canvas,
) -> UiTextContribution {
    let (sorting_layer, sorting_order, hierarchy_order) = rect.draw_order();
    let atlas_size = text.atlas.size.as_vec2();
    let shift = snap_offset(text, rect, canvas);
    let quads = text
        .glyphs
        .iter()
        .filter_map(|g| glyph::quad(rect, g, atlas_size, shift))
        .collect();
    let texture = if text.atlas.alpha.is_empty() {
        None
    } else {
        Some(SceneTexture {
            width: text.atlas.size.x,
            height: text.atlas.size.y,
            bytes: text.atlas.alpha.clone(),
        })
    };
    UiTextContribution {
        object: rect.object,
        canvas: rect.canvas,
        overlay,
        sorting_layer,
        sorting_order,
        hierarchy_order,
        clip_rect: [0; 4],
        color,
        texture,
        quads,
    }
}

fn validate_missing_text_layout(
    world: &World,
    object: ObjectHandle,
    roots: &std::collections::BTreeMap<ObjectHandle, ObjectHandle>,
) -> Result<(), WorldError> {
    if !world.active_in_hierarchy(object)? {
        return Ok(());
    }
    let mut current = Some(object);
    while let Some(node) = current {
        if let Some(&root) = roots.get(&node) {
            let canvas = super::text_geometry::canvas(world, node);
            // A nested canvas inherits the root's camera, regardless of its authored mode.
            if !canvas.enabled || (node == root && !world.camera_canvas_visible(canvas.mode)?) {
                return Ok(());
            }
        }
        current = world.parent(node)?;
    }
    Err(UiError::MissingLayout.into())
}

#[derive(Default)]
struct FrameBudget {
    glyphs: usize,
    pixels: usize,
}
impl FrameBudget {
    fn add(
        &mut self,
        glyphs: usize,
        pixels: usize,
        limits: crate::ui::UiLimits,
    ) -> Result<(), UiError> {
        self.glyphs = self.glyphs.checked_add(glyphs).ok_or(UiError::GlyphLimit)?;
        self.pixels = self.pixels.checked_add(pixels).ok_or(UiError::AtlasLimit)?;
        if self.glyphs > limits.max_glyphs {
            return Err(UiError::GlyphLimit);
        }
        if self.pixels > limits.max_atlas_pixels {
            return Err(UiError::AtlasLimit);
        }
        Ok(())
    }
}

fn graphics(
    layout: &UiLayout,
    clip_context: &clip::ClipContext,
    extracted: Vec<crate::ui::UiGraphic>,
) -> Vec<UiGraphicContribution> {
    let mut graphics: Vec<UiGraphicContribution> = extracted
        .into_iter()
        .map(|graphic| {
            let rect = layout
                .rect(graphic.object)
                .expect("extracted graphic rectangle");
            UiGraphicContribution {
                link: None,
                hierarchy_order: rect.draw_order().2,
                clip_rect: clip::screen_clip(layout, rect, clip_context),
                graphic,
            }
        })
        .collect();
    graphics.sort_by_key(|c| {
        (
            c.graphic.sorting_layer,
            c.graphic.sorting_order,
            c.hierarchy_order,
        )
    });
    graphics
}

pub(super) fn field_clip(
    layout: &UiLayout,
    rect: &RectLayout,
    context: &clip::ClipContext,
) -> [u32; 4] {
    clip::screen_clip(layout, rect, context)
}
