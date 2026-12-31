//! The quads of the meshes canvas renderers submit, ready for the presentation.
//! Corners are in the same space as a text glyph's: screen pixels on a screen-space canvas,
//! native world points otherwise.
use crate::presentation::SpriteLighting;
use crate::presentation::extraction::{
    ScreenCamera, SpriteQuad, WorldRenderPlan, camera_admits, ui_corners,
};
use crate::ui::clip::{CanvasClip, ClipQuad};
use crate::ui::group::{effective_alpha, groups_by_object};
use crate::ui::tint::{channel, modulate, unit};
use crate::ui::{CanvasRenderer, RectLayout, UiLayout, UiMaterial, UiTexture};
use crate::{ComponentDesc, ObjectHandle, World, WorldError};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiGraphicQuad {
    pub corners: [[f32; 3]; 4],
    /// As `SpriteQuad::uv_rect`.
    pub uv_rect: [f32; 4],
    /// The renderer's colour times each vertex colour times the inherited alpha, in the
    /// order of `corners`.
    pub colors: [[f32; 4]; 4],
    /// The extra texture coordinates of each corner, in the order of `corners`.
    pub extra_uv: [super::UiExtraUv; 4],
}

/// What one canvas renderer draws.
#[derive(Clone, Debug, PartialEq)]
pub struct UiGraphic {
    pub object: ObjectHandle,
    pub canvas: ObjectHandle,
    pub overlay: bool,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    pub sort_key: crate::DrawSortKey,
    /// The texture the quads sample, or none for plain colour. A `Target` is kept when the world
    /// no longer holds it; the player decides what a missing render texture draws.
    pub texture: Option<UiTexture>,
    /// The material of the renderer that a program draws, or none when the engine draws the
    /// graphic with its own look (see `draws_natively`), has no material or a destroyed one.
    pub material: Option<UiMaterial>,
    pub quads: Vec<UiGraphicQuad>,
    /// Unpaired triangle-list vertices in the same drawn space as quads.
    pub triangles: Vec<[super::UiVertex; 3]>,
}

/// The graphics of every canvas renderer that is drawn, in hierarchy order: depth first, siblings
/// in the order the world lists them, roots in object order. A renderer is drawn when its object
/// has a rectangle in `layout` (so it is active under an enabled canvas), it is not culled, it
/// has a mesh, and the alpha it inherits is above zero.
pub fn extract_graphics(world: &World, layout: &UiLayout) -> Result<Vec<UiGraphic>, WorldError> {
    extract_graphics_in(&ScreenCamera::new(world), layout)
}

pub(crate) fn extract_graphics_in(
    screen: &ScreenCamera<'_>,
    layout: &UiLayout,
) -> Result<Vec<UiGraphic>, WorldError> {
    let world = screen.world;
    let groups = groups_by_object(world.published_components());
    let camera = screen.selected()?.map(|selected| selected.camera);
    let roots = root_canvases(world);
    extract_graphics_from_maps(world, layout, &groups, &roots, camera)
}

pub(super) fn extract_graphics_from_maps(
    world: &World,
    layout: &UiLayout,
    groups: &BTreeMap<ObjectHandle, super::CanvasGroup>,
    roots: &BTreeMap<ObjectHandle, ObjectHandle>,
    camera: Option<&crate::presentation::Camera>,
) -> Result<Vec<UiGraphic>, WorldError> {
    let rects: BTreeMap<ObjectHandle, &RectLayout> =
        layout.rects.iter().map(|r| (r.object, r)).collect();
    let order = hierarchy_order(world)?;
    #[cfg(test)]
    super::extraction_tests::count(super::extraction_tests::Work::Rows, None);
    let mut found = Vec::new();
    for component in world.published_components() {
        let Some(rect) = rects.get(&component.object) else {
            continue;
        };
        let root_rect = |canvas| rects.get(roots.get(&canvas)?).copied();
        if let Some(graphic) = extract_graphic(world, component, rect, groups, camera, root_rect)? {
            let at = order.get(&component.object).copied().unwrap_or(usize::MAX);
            found.push((at, graphic));
        }
        // Pops are emitted by the contribution layer, which can sort them after their
        // descendants' text as well as graphics. This legacy path stays graphics-only.
    }
    found.sort_by_key(|(at, _)| *at);
    Ok(found.into_iter().map(|(_, graphic)| graphic).collect())
}

pub(super) fn extract_graphic<'a>(
    world: &World,
    component: &crate::ComponentSnapshot,
    rect: &RectLayout,
    groups: &BTreeMap<ObjectHandle, super::CanvasGroup>,
    camera: Option<&crate::presentation::Camera>,
    root_rect: impl FnOnce(ObjectHandle) -> Option<&'a RectLayout>,
) -> Result<Option<UiGraphic>, WorldError> {
    let ComponentDesc::CanvasRenderer(renderer) = &component.desc else {
        return Ok(None);
    };
    // Stored alphas stay as authored; the alpha drawn is clamped to 0 through 1 here, so a
    // product that is NaN or not above zero draws nothing.
    let alpha = unit(renderer.alpha) * unit(effective_alpha(world, groups, component.object)?);
    let overlay = rect.on_screen();
    if renderer.flags.cull
        || alpha <= 0.
        || (!overlay && !camera_admits(world, camera, component.object)?)
    {
        return Ok(None);
    }
    let clip = renderer
        .clip_rect
        .and_then(|clip| CanvasClip::new(clip, root_rect(rect.canvas)?.local_to_world));
    let material = UiMaterial::of(world, renderer.world_material);
    let sort_key = graphic_sort_key(world, component.object, rect)?;
    Ok(graphic(
        renderer,
        rect,
        (overlay, alpha, clip),
        material,
        sort_key,
    ))
}

/// The key a graphic sorts by. A mask's pop draw uses the same key as the mask.
fn graphic_sort_key(
    world: &World,
    object: ObjectHandle,
    rect: &RectLayout,
) -> Result<crate::DrawSortKey, WorldError> {
    if rect.on_screen() {
        Ok(crate::DrawSortKey::ungrouped(
            rect.sorting_layer,
            rect.sorting_order,
        ))
    } else {
        world.draw_sort_key(object, rect.sorting_layer, rect.sorting_order)
    }
}

/// The pop draw for `renderer` when its pop slot 0 holds a game material: the mask's own
/// geometry and clip rectangle, drawn with the pop material. None when there is no pop
/// material, when the renderer is culled or invisible, or when the pop has no visible quad.
pub(super) fn extract_pop<'a>(
    world: &World,
    component: &crate::ComponentSnapshot,
    rect: &RectLayout,
    groups: &BTreeMap<ObjectHandle, super::CanvasGroup>,
    camera: Option<&crate::presentation::Camera>,
    root_rect: impl FnOnce(ObjectHandle) -> Option<&'a RectLayout>,
) -> Result<Option<UiGraphic>, WorldError> {
    let ComponentDesc::CanvasRenderer(renderer) = &component.desc else {
        return Ok(None);
    };
    let Some(pop) = UiMaterial::of(world, renderer.pop_world_material) else {
        return Ok(None);
    };
    let overlay = rect.on_screen();
    if renderer.flags.cull || !overlay && !camera_admits(world, camera, component.object)? {
        return Ok(None);
    }
    let alpha = unit(renderer.alpha) * unit(effective_alpha(world, groups, component.object)?);
    if alpha <= 0. {
        return Ok(None);
    }
    let clip = renderer
        .clip_rect
        .and_then(|clip| CanvasClip::new(clip, root_rect(rect.canvas)?.local_to_world));
    let sort_key = graphic_sort_key(world, component.object, rect)?;
    Ok(graphic(
        renderer,
        rect,
        (overlay, alpha, clip),
        Some(pop),
        sort_key,
    ))
}

fn graphic(
    renderer: &CanvasRenderer,
    rect: &RectLayout,
    (overlay, alpha, clip): (bool, f32, Option<CanvasClip>),
    material: Option<UiMaterial>,
    sort_key: crate::DrawSortKey,
) -> Option<UiGraphic> {
    let found = renderer.geometry.as_ref()?.quads();
    let tint = [
        channel(renderer.color[0]),
        channel(renderer.color[1]),
        channel(renderer.color[2]),
        unit(renderer.color[3]) * alpha,
    ];
    let quads = found
        .quads
        .iter()
        .filter_map(|quad| {
            let whole = ClipQuad {
                world: quad
                    .positions
                    .map(|p| rect.local_to_world.transform_point3(glam::Vec3::from(p))),
                uv_rect: quad.uv_rect,
                extra_uv: quad.extra_uv,
                colors: quad.colors,
            };
            let drawn = match clip {
                Some(clip) => clip.clip(whole)?,
                None => whole,
            };
            Some(UiGraphicQuad {
                corners: drawn.world.map(|p| rect.drawn_world_point(p).to_array()),
                uv_rect: drawn.uv_rect,
                colors: drawn.colors.map(|color| modulate(tint, color)),
                extra_uv: drawn.extra_uv,
            })
        })
        .collect();
    Some(UiGraphic {
        object: rect.object,
        canvas: rect.canvas,
        overlay,
        sorting_layer: rect.sorting_layer,
        sorting_order: rect.sorting_order,
        sort_key,
        texture: renderer.graphic_texture,
        material,
        quads,
        triangles: found
            .triangles
            .into_iter()
            .map(|vertices| {
                vertices.map(|mut v| {
                    v.position = rect.drawn_point(glam::Vec3::from(v.position)).to_array();
                    v.color = modulate(tint, v.color);
                    v
                })
            })
            .collect(),
    })
}

/// The topmost canvas above (or at) each canvas object: the canvas whose space clip rectangles
/// are measured in.
pub(super) fn root_canvases(world: &World) -> BTreeMap<ObjectHandle, ObjectHandle> {
    #[cfg(test)]
    super::extraction_tests::count(super::extraction_tests::Work::Roots, None);
    let canvases = world
        .published_components()
        .filter(|c| matches!(c.desc, ComponentDesc::Canvas(_)))
        .map(|c| c.object)
        .collect();
    canvas_roots(world, &canvases)
}

pub(super) fn canvas_roots(
    world: &World,
    canvases: &BTreeSet<ObjectHandle>,
) -> BTreeMap<ObjectHandle, ObjectHandle> {
    canvases
        .iter()
        .map(|&canvas| {
            let mut root = canvas;
            let mut current = world.parent(canvas).ok().flatten();
            while let Some(node) = current {
                if canvases.contains(&node) {
                    root = node;
                }
                current = world.parent(node).ok().flatten();
            }
            (canvas, root)
        })
        .collect()
}

/// Each object's place in a depth-first walk of the hierarchy.
pub(super) fn hierarchy_order(world: &World) -> Result<BTreeMap<ObjectHandle, usize>, WorldError> {
    #[cfg(test)]
    super::extraction_tests::count(super::extraction_tests::Work::Topology, None);
    let mut order = BTreeMap::new();
    for object in world.published_objects() {
        if world.parent(object)?.is_some() {
            continue;
        }
        for node in world.subtree(object)? {
            order.insert(node, order.len());
        }
    }
    Ok(order)
}

/// Adds the quads of `graphics` to the frame, in the order given. The frame sorts its quads
/// stably by overlay, layer and order, so quads with equal keys keep the hierarchy order
/// `extract_graphics` returns. Call it before `append_ui_from` to draw the quads under the
/// engine's own text of the same sorting key.
pub fn append_graphics<'a>(
    plan: &mut WorldRenderPlan,
    graphics: impl IntoIterator<Item = &'a UiGraphic>,
) -> Result<(), worldrunner_camera::ViewError> {
    // A game's material has no path that draws it yet, and the plain quad would show it as white.
    for graphic in graphics.into_iter().filter(|g| g.material.is_none()) {
        let texture = match graphic.texture {
            None => None,
            Some(UiTexture::Image(id)) => Some(id),
            // Sprite quads sample stored images; a render texture reaches the screen through the
            // overlay draw list only.
            Some(UiTexture::Coverage(_) | UiTexture::Target(_)) => continue,
        };
        let triangles = graphic.triangles.iter().map(|&[a, b, c]| UiGraphicQuad {
            corners: [a.position, b.position, c.position, c.position],
            uv_rect: [a.uv[0], 1. - c.uv[1], c.uv[0], 1. - a.uv[1]],
            colors: [a.color, b.color, c.color, c.color],
            extra_uv: [a.extra_uv, b.extra_uv, c.extra_uv, c.extra_uv],
        });
        for quad in graphic.quads.iter().copied().chain(triangles) {
            plan.quads.push(SpriteQuad {
                lighting: SpriteLighting::Unlit,
                overlay: graphic.overlay,
                corners: ui_corners(plan.camera.as_ref(), quad.corners, graphic.overlay)?,
                uv_rect: quad.uv_rect,
                color: quad.colors[0],
                texture,
                sorting_layer: graphic.sorting_layer,
                sorting_order: graphic.sorting_order,
                sort_key: graphic.sort_key.clone(),
            });
        }
    }
    plan.quads
        .sort_by(|a, b| (a.overlay, &a.sort_key).cmp(&(b.overlay, &b.sort_key)));
    Ok(())
}
