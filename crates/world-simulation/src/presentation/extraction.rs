//! Pathless extraction from the sole native world into shared scene geometry.
use super::sprite_quads::extract_sprite_quads;
use crate::presentation::CoverageTexture as SceneTexture;
use crate::presentation::{Camera, Projection, Sprite, sprite_corners};
use crate::world::ComponentSnapshot;
use crate::{ComponentDesc, World, WorldError};
use glam::{Mat4, Vec3};
use std::cell::OnceCell;
use std::collections::BTreeMap;
use worldrunner_camera::{
    CameraLens, CameraPose, CameraState, ResolvedView, ViewConvention, ViewHandedness, Viewport,
    resolve,
};

#[derive(Clone, Debug, PartialEq)]
pub struct SpriteQuad {
    pub lighting: super::SpriteLighting,
    pub overlay: bool,
    pub corners: [[f32; 3]; 4],
    pub uv_rect: [f32; 4],
    pub color: [f32; 4],
    pub texture: Option<u64>,
    pub sorting_layer: i32,
    pub sorting_order: i32,
    pub sort_key: crate::DrawSortKey,
}
#[derive(Clone, Debug, PartialEq)]
pub struct WorldRenderPlan {
    pub camera: Option<ResolvedView>,
    pub camera_state: Option<CameraState>,
    pub clear: [f64; 4],
    pub quads: Vec<SpriteQuad>,
    pub textures: BTreeMap<u64, SceneTexture>,
}
pub fn extract_world(world: &World, viewport: [u32; 2]) -> Result<WorldRenderPlan, WorldError> {
    extract_world_in(&ScreenCamera::new(world), viewport)
}

/// Retargets a stored plan's camera to `viewport` by re-resolving its stored
/// camera state there. The stored state is the authoritative pose and lens,
/// so the retargeted view unprojects overlay corners at the new size exactly
/// as a fresh extraction at that size would. Returns `Ok(false)` when the
/// plan carries no camera.
pub fn retarget_plan_camera(
    plan: &mut WorldRenderPlan,
    viewport: [u32; 2],
) -> Result<bool, WorldError> {
    let Some(mut state) = plan.camera_state else {
        return Ok(false);
    };
    if plan.camera.is_some_and(|camera| {
        (camera.viewport().width, camera.viewport().height) == (viewport[0], viewport[1])
    }) {
        return Ok(true);
    }
    state.viewport = Viewport {
        width: viewport[0],
        height: viewport[1],
    };
    plan.camera =
        Some(resolve(&state).map_err(|_| {
            WorldError::InvalidComponent(crate::ComponentError::InvalidPresentation)
        })?);
    plan.camera_state = Some(state);
    Ok(true)
}

pub(super) fn extract_world_in(
    screen: &ScreenCamera<'_>,
    viewport: [u32; 2],
) -> Result<WorldRenderPlan, WorldError> {
    let world = screen.world;
    let lighting = super::lighting::GlobalLighting::from_world(world)?;
    let mut result = WorldRenderPlan {
        camera: None,
        camera_state: None,
        clear: [0., 0., 0., 1.],
        quads: vec![],
        textures: BTreeMap::new(),
    };
    let selected = screen.selected()?;
    let mask = selected.map_or(u32::MAX, |selected| selected.camera.culling_mask);
    result.quads = extract_sprite_quads(world, mask, &lighting)?;
    if let Some((selected, state)) = presented_camera(world, viewport)? {
        result.clear = selected.camera.clear_color()?;
        result.camera = Some(resolve(&state).map_err(|_| {
            WorldError::InvalidComponent(crate::ComponentError::InvalidPresentation)
        })?);
        result.camera_state = Some(state);
    }
    result
        .quads
        .sort_by(|a, b| (a.overlay, &a.sort_key).cmp(&(b.overlay, &b.sort_key)));
    Ok(result)
}
/// The basis change from the native world's axes to the view's.
pub fn view_basis() -> Mat4 {
    Mat4::from_cols_array(&[
        1., 0., 0., 0., 0., 0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 1.,
    ])
}
#[cfg(all(test, feature = "ui"))]
std::thread_local! {
    pub(super) static CAMERA_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy)]
pub struct SelectedCamera<'a> {
    pub component: &'a ComponentSnapshot,
    pub camera: &'a Camera,
}

/// Camera selection shared by the consumers of one immutable world extraction. Resolve at the
/// first use so extraction still reports earlier validation errors before camera errors.
pub struct ScreenCamera<'a> {
    pub(crate) world: &'a World,
    selected: OnceCell<Result<Option<SelectedCamera<'a>>, WorldError>>,
}

impl<'a> ScreenCamera<'a> {
    pub fn new(world: &'a World) -> Self {
        Self {
            world,
            selected: OnceCell::new(),
        }
    }

    pub fn selected(&self) -> Result<Option<SelectedCamera<'a>>, WorldError> {
        self.selected
            .get_or_init(|| selected_camera(self.world))
            .as_ref()
            .copied()
            .map_err(Clone::clone)
    }
}

/// The enabled camera on an active object that draws to the screen. A camera that clears beats
/// one that keeps the lower camera's output; then highest depth wins, with ties in component order.
fn selected_camera(world: &World) -> Result<Option<SelectedCamera<'_>>, WorldError> {
    let cache = *world.camera_selection_cache.borrow();
    if let Some((cursor, selected)) = cache
        && let crate::FeedChanges::Changes {
            cursor: current,
            batch,
        } = world.feed_changes_since(cursor, crate::ChangeChannels::CAMERA)
        && batch.is_empty()
    {
        *world.camera_selection_cache.borrow_mut() = Some((current, selected));
        if let Some(handle) = selected {
            if let Ok(component) = world.component(handle)
                && let ComponentDesc::Camera(camera) = &component.desc
            {
                return Ok(Some(SelectedCamera { component, camera }));
            }
        } else {
            return Ok(None);
        }
    }
    let selected = scan_selected_camera(world)?;
    *world.camera_selection_cache.borrow_mut() = Some((
        world.feed_cursor(),
        selected.map(|selected| selected.component.handle),
    ));
    Ok(selected)
}

/// The stored camera components, in the arena order the published walk reports them. The
/// camera index of the store keeps this off the whole-store walk.
fn camera_components(world: &World) -> Vec<&ComponentSnapshot> {
    world
        .component_store()
        .camera_ids()
        .filter_map(|id| world.component_store().get(id))
        .filter(|component| !world.is_unpublished(component.object))
        .collect()
}

pub(super) fn scan_selected_camera(
    world: &World,
) -> Result<Option<SelectedCamera<'_>>, WorldError> {
    #[cfg(all(test, feature = "ui"))]
    CAMERA_SCANS.set(CAMERA_SCANS.get() + 1);
    let mut selected: Option<SelectedCamera<'_>> = None;
    for component in camera_components(world) {
        let ComponentDesc::Camera(camera) = &component.desc else {
            continue;
        };
        if camera.enabled
            && camera.draws_to_screen()
            && world.camera_buffers(component.handle).is_none()
            && selected.is_none_or(|best| camera.outranks(*best.camera))
            && world.active_in_hierarchy(component.object)?
        {
            selected = Some(SelectedCamera { component, camera });
        }
    }
    Ok(selected)
}
/// Whether the selected camera's culling mask admits the object's layer; without a camera
/// nothing is culled.
#[cfg(feature = "ui")]
pub(crate) fn camera_admits(
    world: &World,
    camera: Option<&Camera>,
    object: crate::ObjectHandle,
) -> Result<bool, WorldError> {
    match camera {
        Some(camera) => Ok(camera.sees_layer(world.object_layer(object)?)),
        None => Ok(true),
    }
}
/// The camera the presentation presents for `viewport`, with its state: the
/// selected camera on an active object, in the view basis. One selection for
/// the export header and for the camera-only read, so the two cannot pick
/// different cameras. `None` when no camera draws to the screen or the
/// selected camera is inactive.
pub fn presented_camera(
    world: &World,
    viewport: [u32; 2],
) -> Result<Option<(SelectedCamera<'_>, CameraState)>, WorldError> {
    let Some(selected) = ScreenCamera::new(world).selected()? else {
        return Ok(None);
    };
    if !world.active_in_hierarchy(selected.component.object)? {
        return Ok(None);
    }
    let basis = view_basis();
    let matrix = basis * world.presented_matrix(selected.component.object)?;
    let state = camera_state(
        world,
        selected.component.object,
        *selected.camera,
        matrix,
        basis,
        viewport,
    )?;
    Ok(Some((selected, state)))
}

fn camera_state(
    world: &World,
    object: crate::ObjectHandle,
    camera: crate::presentation::Camera,
    matrix: Mat4,
    basis: Mat4,
    viewport: [u32; 2],
) -> Result<CameraState, WorldError> {
    let rotation = world.world_rotation(object)?;
    let state = CameraState {
        pose: CameraPose {
            eye_meters: matrix.w_axis.truncate().as_dvec3(),
            forward: basis.transform_vector3(rotation * Vec3::Z).as_dvec3(),
            up: basis.transform_vector3(rotation * Vec3::Y).as_dvec3(),
        },
        lens: camera_lens(camera),
        viewport: Viewport {
            width: viewport[0],
            height: viewport[1],
        },
        convention: ViewConvention {
            handedness: ViewHandedness::DirectXLeftHanded,
        },
    };
    Ok(state)
}
fn camera_lens(camera: crate::presentation::Camera) -> CameraLens {
    let near_meters = f64::from(camera.near);
    let far_meters = f64::from(camera.far);
    match camera.projection {
        Projection::Perspective => CameraLens::Perspective {
            vertical_fov_radians: f64::from(camera.field_of_view).to_radians(),
            near_meters,
            far_meters,
        },
        Projection::Orthographic => CameraLens::Orthographic {
            half_height_meters: f64::from(camera.half_height),
            near_meters,
            far_meters,
        },
    }
}
pub(super) fn quad(
    sprite: Sprite,
    matrix: Mat4,
    color: [f32; 4],
    flip_x: bool,
    flip_y: bool,
    sorting: [i32; 2],
) -> SpriteQuad {
    let [x, y, width, height] = sprite.rect;
    let [tw, th] = glam::UVec2::from_array(sprite.texture_size)
        .as_vec2()
        .to_array();
    let mut uv_rect = [
        x / tw,
        1. - (y + height) / th,
        (x + width) / tw,
        1. - y / th,
    ];
    if flip_x {
        uv_rect.swap(0, 2);
    }
    if flip_y {
        uv_rect.swap(1, 3);
    }
    let mut corners = sprite_corners(sprite, matrix, false, false);
    if flip_x || flip_y {
        let [left, bottom, right, top] = sprite.bounds();
        let [left, right] = if flip_x {
            [-right, -left]
        } else {
            [left, right]
        };
        let [bottom, top] = if flip_y {
            [-top, -bottom]
        } else {
            [bottom, top]
        };
        corners = [[left, bottom], [right, bottom], [right, top], [left, top]]
            .map(|[x, z]| matrix.transform_point3(Vec3::new(x, z, 0.)).to_array());
    }
    SpriteQuad {
        lighting: super::SpriteLighting::Unlit,
        overlay: false,
        corners,
        uv_rect,
        color,
        texture: Some(sprite.texture),
        sorting_layer: sorting[0],
        sorting_order: sorting[1],
        sort_key: crate::DrawSortKey::ungrouped(sorting[0], sorting[1]),
    }
}

#[cfg(feature = "ui")]
pub fn append_ui(
    plan: &mut WorldRenderPlan,
    ui: &crate::ui::contribution::UiRenderPlan,
) -> Result<(), worldrunner_camera::ViewError> {
    let next = plan
        .textures
        .keys()
        .copied()
        .chain(plan.quads.iter().filter_map(|q| q.texture))
        .max()
        .map_or(Some(0), |n| n.checked_add(1))
        .ok_or(worldrunner_camera::ViewError::InvalidWorldPoint)?;
    append_ui_from(plan, ui, next)
}

#[cfg(feature = "ui")]
pub fn append_ui_from(
    plan: &mut WorldRenderPlan,
    ui: &crate::ui::contribution::UiRenderPlan,
    mut next: u64,
) -> Result<(), worldrunner_camera::ViewError> {
    if let Some(camera) = plan.camera {
        if ui.layout.viewport != glam::UVec2::new(camera.viewport().width, camera.viewport().height)
        {
            return Err(worldrunner_camera::ViewError::InvalidScreenPoint);
        }
    } else if ui
        .texts
        .iter()
        .any(|text| text.overlay && !text.quads.is_empty())
    {
        return Err(worldrunner_camera::ViewError::InvalidWorldPoint);
    }
    append_text_graphics(plan, &ui.graphics)?;
    for text in &ui.texts {
        let screen = text_screen(&ui.layout, text, plan.camera.is_some());
        let overlay = text.overlay || screen.is_some();
        let Some(texture) = &text.texture else {
            continue;
        };
        let id = next;
        next = next
            .checked_add(1)
            .ok_or(worldrunner_camera::ViewError::InvalidWorldPoint)?;
        let texture = glyph_texture(texture);
        plan.textures.insert(id, texture);
        for glyph in &text.quads {
            let drawn = screen.map_or(glyph.corners, |pixels| {
                glyph
                    .corners
                    .map(|c| pixels.transform_point3(Vec3::from(c)).to_array())
            });
            let corners = ui_corners(plan.camera.as_ref(), drawn, overlay)?;
            let uv = glyph.uv;
            plan.quads.push(SpriteQuad {
                lighting: super::SpriteLighting::Unlit,
                overlay,
                corners,
                uv_rect: [uv[0][0], uv[2][1], uv[2][0], uv[0][1]],
                color: std::array::from_fn(|i| text.color[i] * glyph.color[i]),
                texture: Some(id),
                sorting_layer: text.sorting_layer,
                sorting_order: text.sorting_order,
                sort_key: text.sort_key.clone(),
            });
        }
    }
    plan.quads
        .sort_by(|a, b| (a.overlay, &a.sort_key).cmp(&(b.overlay, &b.sort_key)));
    Ok(())
}

#[cfg(feature = "ui")]
fn append_text_graphics(
    plan: &mut WorldRenderPlan,
    graphics: &[crate::ui::contribution::UiGraphicContribution],
) -> Result<(), worldrunner_camera::ViewError> {
    let decorations = graphics
        .iter()
        .filter(|g| g.link.is_some())
        .map(|g| &g.graphic);
    crate::ui::append_graphics(plan, decorations)
}

/// The map from a text's world points to screen pixels when the presentation draws it on the
/// screen although its glyphs are world points: text on a screen space camera canvas, drawn over
/// the presented camera's picture where its own camera puts it, like the canvas's graphics.
#[cfg(feature = "ui")]
fn text_screen(
    layout: &crate::ui::UiLayout,
    text: &crate::ui::contribution::UiTextContribution,
    presented: bool,
) -> Option<glam::Mat4> {
    if text.overlay || !presented {
        return None;
    }
    layout
        .rect(text.object)
        .and_then(|rect| rect.pixels_from_world)
}

/// Raster depth overlay corners are unprojected at. The near plane itself (depth 0) is the clip
/// boundary, where rounding clips a perspective camera's overlay; halfway keeps every corner
/// inside the view for both lens kinds, and overlays draw after the world without a depth test.
#[cfg(feature = "ui")]
pub(crate) const OVERLAY_DEPTH: f32 = 0.5;

/// A UI element's corners as the presentation draws them. Overlay corners are screen pixels
/// counted from the bottom, which the camera turns into world points at [`OVERLAY_DEPTH`]; other
/// corners are points of the native world and change to the view's axes.
#[cfg(feature = "ui")]
pub(crate) fn ui_corners(
    camera: Option<&worldrunner_camera::ResolvedView>,
    corners: [[f32; 3]; 4],
    overlay: bool,
) -> Result<[[f32; 3]; 4], worldrunner_camera::ViewError> {
    if !overlay {
        return Ok(corners.map(|[x, y, z]| [x, -z, y]));
    }
    let camera = camera.ok_or(worldrunner_camera::ViewError::InvalidWorldPoint)?;
    let height = glam::UVec2::new(camera.viewport().width, camera.viewport().height)
        .as_vec2()
        .y;
    let mut result = corners;
    for corner in &mut result {
        *corner = camera
            .screen_to_world(Vec3::new(corner[0], height - corner[1], OVERLAY_DEPTH))?
            .to_array();
    }
    Ok(result)
}

#[cfg(feature = "ui")]
fn glyph_texture(texture: &SceneTexture) -> SceneTexture {
    SceneTexture {
        width: texture.width,
        height: texture.height,
        bytes: texture
            .bytes
            .iter()
            .flat_map(|&alpha| [255, 255, 255, alpha])
            .collect::<Vec<_>>()
            .into(),
    }
}

/// Extracts an immutable native renderer observation, including managed-host copy-outs.
pub fn extract_sprite(
    renderer: &crate::presentation::SpriteRenderer,
    matrix: Mat4,
) -> Option<SpriteQuad> {
    if !renderer.enabled {
        return None;
    }
    let sprite = renderer.sprite?;
    let basis = Mat4::from_cols_array(&[
        1., 0., 0., 0., 0., 0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 1.,
    ]);
    let mut result = quad(
        sprite,
        basis * matrix,
        renderer.color,
        renderer.flip_x,
        renderer.flip_y,
        [renderer.sorting_layer, renderer.sorting_order],
    );
    result.lighting = renderer.lighting;
    Some(result)
}
