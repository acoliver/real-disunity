//! Pathless CPU UI contributions for the existing scene compositor.
//! Texture coverage is linear R8; a glyph quad samples it as alpha. Overlay
//! vertices are pixels, other vertices use the native world basis. Rendering
//! and GPU resource lifetimes remain the scene renderer's responsibility.

pub(super) mod clip;
mod glyph;
mod underline;

use super::text_geometry::snap_offset;
use crate::presentation::CoverageTexture as SceneTexture;
use crate::presentation::extraction::{ScreenCamera, camera_admits};
use crate::ui::group::{effective_alpha, groups_by_object};
use crate::ui::{Canvas, CanvasMode, FontBook, RectLayout, TextLayout, UiError, UiLayout};
use crate::{ComponentDesc, ComponentHandle, ComponentSnapshot, ObjectHandle, World, WorldError};
use glam::Vec2;
use std::collections::BTreeMap;

pub(super) fn sort_key(
    layer: i32,
    order: i32,
    hierarchy: usize,
    is_text: bool,
    pop_of: Option<usize>,
) -> (i32, i32, usize, u8, std::cmp::Reverse<usize>) {
    let rank = if pop_of.is_some() {
        2
    } else {
        u8::from(is_text)
    };
    (
        layer,
        order,
        hierarchy,
        rank,
        std::cmp::Reverse(pop_of.unwrap_or(usize::MAX)),
    )
}

pub(super) fn graphic_sort_key(
    row: &UiGraphicContribution,
) -> (i32, i32, usize, u8, std::cmp::Reverse<usize>) {
    sort_key(
        row.graphic.sorting_layer,
        row.graphic.sorting_order,
        row.hierarchy_order,
        false,
        row.pop_of,
    )
}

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
    pub sort_key: crate::DrawSortKey,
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
    /// The mask's own hierarchy order when this graphic is a mask pop draw.
    pub pop_of: Option<usize>,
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
    extract_ui_in(&ScreenCamera::new(world), fonts, viewport)
}

pub(crate) fn extract_ui_in(
    screen: &ScreenCamera<'_>,
    fonts: &FontBook,
    viewport: [u32; 2],
) -> Result<UiRenderPlan, WorldError> {
    let layout = screen
        .world
        .ui_layout(viewport.into(), &crate::ui::UiLayoutRules::default())?;
    extract_ui_layout_in(screen, fonts, layout).map(|(plan, _)| plan)
}

/// Extract a freshly resolved layout, including caller-owned menu rules and scroll clips.
pub fn extract_ui_layout(
    world: &World,
    fonts: &FontBook,
    layout: UiLayout,
) -> Result<UiRenderPlan, WorldError> {
    extract_ui_layout_in(&ScreenCamera::new(world), fonts, layout).map(|(plan, _)| plan)
}

pub(super) fn extract_ui_layout_in(
    screen: &ScreenCamera<'_>,
    fonts: &FontBook,
    layout: UiLayout,
) -> Result<(UiRenderPlan, Vec<super::UiGraphic>), WorldError> {
    let world = screen.world;
    let clip_context = clip::ClipContext::new(world);
    let mut texts = Vec::new();
    let mut underlines = Vec::new();
    let mut budget = FrameBudget::default();
    let groups = groups_by_object(world.published_components());
    let camera = screen.selected()?.map(|selected| selected.camera);
    let context = RowContext::new(world, fonts, &layout, &groups, &clip_context, camera);
    for component in world.published_components() {
        if let Some(row) = context.text(component)? {
            row.append(&mut budget, fonts.limits(), &mut texts, &mut underlines)?;
        }
    }
    texts.sort_by_key(|t| (t.sorting_layer, t.sorting_order, t.hierarchy_order));
    let legacy = super::graphics::extract_graphics_from_maps(
        world,
        &layout,
        &groups,
        clip_context.roots(),
        camera,
    )?;
    let mut graphics = graphics(&layout, &clip_context, legacy.clone());
    for component in world.published_components() {
        if let Some(pop) = context.pop(component)? {
            graphics.push(pop);
        }
    }
    graphics.extend(underlines);
    graphics.sort_by_key(graphic_sort_key);
    Ok((
        UiRenderPlan {
            layout,
            texts,
            graphics,
        },
        legacy,
    ))
}

#[derive(Clone)]
pub(super) struct TextRow {
    pub(super) glyphs: usize,
    pub(super) pixels: usize,
    pub(super) text: UiTextContribution,
    pub(super) underlines: Vec<UiGraphicContribution>,
}

impl TextRow {
    fn append(
        self,
        budget: &mut FrameBudget,
        limits: super::UiLimits,
        texts: &mut Vec<UiTextContribution>,
        underlines: &mut Vec<UiGraphicContribution>,
    ) -> Result<(), UiError> {
        budget.add(self.glyphs, self.pixels, limits)?;
        texts.push(self.text);
        underlines.extend(self.underlines);
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(super) struct ExtractionRows {
    pub(super) texts: Vec<(ComponentHandle, Result<TextRow, WorldError>)>,

    pub(super) graphics: Vec<(ComponentHandle, UiGraphicContribution)>,
    pub(super) graphic_error: Option<WorldError>,
}

pub(super) fn text_admission(
    world: &World,
    object: ObjectHandle,
    rect: &RectLayout,
    groups: &BTreeMap<ObjectHandle, super::CanvasGroup>,
    camera: Option<&crate::presentation::Camera>,
) -> Result<Option<f32>, WorldError> {
    if rect.mode != CanvasMode::ScreenSpaceOverlay && !camera_admits(world, camera, object)? {
        return Ok(None);
    }
    let alpha = effective_alpha(world, groups, object)?;
    Ok((alpha > 0.).then_some(alpha))
}

struct RowContext<'a> {
    world: &'a World,
    fonts: &'a FontBook,
    rects: BTreeMap<ObjectHandle, &'a RectLayout>,
    viewport: glam::UVec2,
    groups: &'a BTreeMap<ObjectHandle, super::CanvasGroup>,
    clips: &'a clip::ClipContext,
    camera: Option<&'a crate::presentation::Camera>,
}

impl<'a> RowContext<'a> {
    fn new(
        world: &'a World,
        fonts: &'a FontBook,
        layout: &'a UiLayout,
        groups: &'a BTreeMap<ObjectHandle, super::CanvasGroup>,
        clips: &'a clip::ClipContext,
        camera: Option<&'a crate::presentation::Camera>,
    ) -> Self {
        Self {
            world,
            fonts,
            rects: layout.rects.iter().map(|r| (r.object, r)).collect(),
            viewport: layout.viewport,
            groups,
            clips,
            camera,
        }
    }

    fn clip(&self, rect: &RectLayout) -> [u32; 4] {
        clip::screen_clip_with(self.viewport, rect, self.clips, |object| {
            self.rects.get(&object).copied()
        })
    }

    fn text(&self, component: &ComponentSnapshot) -> Result<Option<TextRow>, WorldError> {
        let ComponentDesc::Text(run) = &component.desc else {
            return Ok(None);
        };
        if !run.enabled {
            return Ok(None);
        }
        let Some(rect) = self.rects.get(&component.object) else {
            validate_missing_text_layout(self.world, component.object, self.clips.roots())?;
            return Ok(None);
        };
        let canvas = super::text_geometry::canvas(self.world, rect.canvas);
        let overlay = rect.mode == CanvasMode::ScreenSpaceOverlay;
        let Some(alpha) =
            text_admission(self.world, component.object, rect, self.groups, self.camera)?
        else {
            return Ok(None);
        };
        let text = self.fonts.layout(
            run,
            rect.size.max(Vec2::ZERO),
            super::GlyphRaster::default(),
        )?;
        let mut color = run.color;
        color[3] *= alpha;
        let clip = clip::text_clip(self.clip(rect), rect);
        let mut draw = contribution(rect, &text, overlay, color, canvas);
        if !overlay {
            draw.sort_key = self.world.draw_sort_key(
                component.object,
                draw.sorting_layer,
                draw.sorting_order,
            )?;
        }
        let underlines = underline::contributions(
            rect,
            &text,
            snap_offset(&text, rect, canvas),
            run.font_size,
            (color, clip),
            &draw.sort_key,
        );
        draw.clip_rect = clip;
        Ok(Some(TextRow {
            glyphs: run.text.chars().filter(|c| *c != '\r').count(),
            pixels: text.atlas.alpha.len(),
            text: draw,
            underlines,
        }))
    }

    fn graphic(
        &self,
        component: &ComponentSnapshot,
    ) -> Result<Option<UiGraphicContribution>, WorldError> {
        let Some(rect) = self.rects.get(&component.object) else {
            return Ok(None);
        };
        let graphic = super::graphics::extract_graphic(
            self.world,
            component,
            rect,
            self.groups,
            self.camera,
            |canvas| self.rects.get(self.clips.roots().get(&canvas)?).copied(),
        )?;
        Ok(graphic.map(|graphic| UiGraphicContribution {
            link: None,
            graphic,
            hierarchy_order: rect.hierarchy_order,
            pop_of: None,
            clip_rect: self.clip(rect),
        }))
    }

    fn pop(
        &self,
        component: &ComponentSnapshot,
    ) -> Result<Option<UiGraphicContribution>, WorldError> {
        let Some(rect) = self.rects.get(&component.object) else {
            return Ok(None);
        };
        let pop = super::graphics::extract_pop(
            self.world,
            component,
            rect,
            self.groups,
            self.camera,
            |canvas| self.rects.get(self.clips.roots().get(&canvas)?).copied(),
        )?;
        Ok(pop.map(|graphic| UiGraphicContribution {
            link: None,
            graphic,
            hierarchy_order: last_descendant_order(self.world, &self.rects, component.object)
                .unwrap_or(rect.hierarchy_order),
            pop_of: Some(rect.hierarchy_order),
            clip_rect: self.clip(rect),
        }))
    }
}

/// The hierarchy order of the last descendant with a resolved rectangle, or None when
/// no descendant has one. A pop sorts after that descendant's draws.
fn last_descendant_order(
    world: &World,
    rects: &BTreeMap<ObjectHandle, &RectLayout>,
    object: ObjectHandle,
) -> Option<usize> {
    world
        .subtree(object)
        .ok()?
        .into_iter()
        .filter(|node| *node != object && rects.contains_key(node))
        .map(|node| rects[&node].hierarchy_order)
        .max()
}

pub(super) fn partition_rows(
    world: &World,
    fonts: &FontBook,
    layout: &UiLayout,
    groups: &BTreeMap<ObjectHandle, super::CanvasGroup>,
    clips: &clip::ClipContext,
    components: &[&ComponentSnapshot],
    camera: Option<&crate::presentation::Camera>,
) -> ExtractionRows {
    let context = RowContext::new(world, fonts, layout, groups, clips, camera);
    let mut rows = ExtractionRows::default();
    for component in components {
        #[cfg(test)]
        crate::ui::extraction_tests::count(
            crate::ui::extraction_tests::Work::RowComponent,
            layout.rect(component.object).map(|rect| rect.canvas),
        );
        rows.texts.extend(
            context
                .text(component)
                .transpose()
                .map(|row| (component.handle, row)),
        );
        match context.graphic(component) {
            Ok(graphic) => rows
                .graphics
                .extend(graphic.map(|graphic| (component.handle, graphic))),
            Err(error) => {
                rows.graphic_error.get_or_insert(error);
            }
        }
        match context.pop(component) {
            Ok(pop) => rows.graphics.extend(pop.map(|pop| (component.handle, pop))),
            Err(error) => {
                rows.graphic_error.get_or_insert(error);
            }
        }
    }
    rows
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
        sort_key: crate::DrawSortKey::ungrouped(sorting_layer, sorting_order),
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
pub(super) struct FrameBudget {
    glyphs: usize,
    pixels: usize,
}
impl FrameBudget {
    pub(super) fn add(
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
    extracted: Vec<super::UiGraphic>,
) -> Vec<UiGraphicContribution> {
    extracted
        .into_iter()
        .map(|graphic| {
            let rect = layout
                .rect(graphic.object)
                .expect("extracted graphic rectangle");
            UiGraphicContribution {
                link: None,
                hierarchy_order: rect.draw_order().2,
                pop_of: None,
                clip_rect: clip::screen_clip(layout, rect, clip_context),
                graphic,
            }
        })
        .collect()
}

pub(super) fn field_clip(
    layout: &UiLayout,
    rect: &RectLayout,
    context: &clip::ClipContext,
) -> [u32; 4] {
    clip::screen_clip(layout, rect, context)
}
