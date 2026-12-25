//! The mesh and texture a canvas renderer draws with. The rules live in world-simulation; this
//! file converts records and validates the pointers.
use std::sync::Arc;

use crate::{
    DisunityResult, callbacks::mutate, errors::AbiError, physics::component,
    textures::FIRST_PLAYER_TEXTURE,
};
use worldrunner_world_simulation::{
    ComponentDesc, World, WorldError,
    graphics::RenderTextureId,
    ui::{CanvasRenderer, UiExtraUv, UiGeometry, UiTexture, UiVertex},
};

/// One mesh vertex: its position in the element's local space, its first texture coordinate
/// (`u`, `v`, then the third and fourth components `uv0_z` and `uv0_w`), the four components of
/// its second texture coordinate (`uv1_*`; zeros for a mesh without one) its colour and its local-space normal.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisunityUiVertex {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub u: f32,
    pub v: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
    pub uv0_z: f32,
    pub uv0_w: f32,
    pub uv1_x: f32,
    pub uv1_y: f32,
    pub uv1_z: f32,
    pub uv1_w: f32,
    pub normal_x: f32,
    pub normal_y: f32,
    pub normal_z: f32,
}

/// What a renderer holds to draw: its texture (0 for none) with the kind that says what the
/// identity names, and the sizes of its mesh.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisunityUiGraphicInfo {
    pub texture: u64,
    pub vertex_count: u32,
    pub index_count: u32,
    /// 0 a stored image identity, 1 a render texture; see `disunity_canvas_renderer_texture_write`.
    pub texture_kind: u32,
    pub padding: u32,
}

/// The texture kinds `DisunityUiGraphicInfo` and `DisunityUiDraw` carry.
pub(crate) mod texture_kind {
    pub const IMAGE: u32 = 0;
    pub const TARGET: u32 = 1;
}

impl From<DisunityUiVertex> for UiVertex {
    fn from(v: DisunityUiVertex) -> Self {
        Self {
            position: [v.x, v.y, v.z],
            normal: [v.normal_x, v.normal_y, v.normal_z],
            uv: [v.u, v.v],
            color: [v.r, v.g, v.b, v.a],
            extra_uv: UiExtraUv {
                uv0_zw: [v.uv0_z, v.uv0_w],
                uv1: [v.uv1_x, v.uv1_y, v.uv1_z, v.uv1_w],
            },
        }
    }
}

impl From<UiVertex> for DisunityUiVertex {
    fn from(v: UiVertex) -> Self {
        Self {
            x: v.position[0],
            y: v.position[1],
            z: v.position[2],
            u: v.uv[0],
            v: v.uv[1],
            r: v.color[0],
            g: v.color[1],
            b: v.color[2],
            a: v.color[3],
            uv0_z: v.extra_uv.uv0_zw[0],
            uv0_w: v.extra_uv.uv0_zw[1],
            uv1_x: v.extra_uv.uv1[0],
            uv1_y: v.extra_uv.uv1[1],
            uv1_z: v.extra_uv.uv1[2],
            uv1_w: v.extra_uv.uv1[3],
            normal_x: v.normal[0],
            normal_y: v.normal[1],
            normal_z: v.normal[2],
        }
    }
}

fn update(
    world: u64,
    handle: u64,
    change: impl FnOnce(&World, &mut CanvasRenderer) -> Result<(), AbiError>,
) -> DisunityResult {
    mutate(world, |s| {
        let id = component(s, handle)?;
        let ComponentDesc::CanvasRenderer(mut renderer) = s.native.component(id)?.desc.clone()
        else {
            return Err("component is not a CanvasRenderer".into());
        };
        change(&s.native, &mut renderer)?;
        s.native
            .set_component(id, ComponentDesc::CanvasRenderer(renderer))?;
        Ok(())
    })
}

/// Sets the mesh the renderer draws from `vertex_count` vertices and `index_count` triangle
/// indices (the first sub-mesh), or clears it when both counts are zero. Rejects, leaving the
/// renderer unchanged, a null pointer for a nonzero count, an index count that is not a multiple
/// of three, an index past the vertices, a position or texture coordinate component that is not finite, a
/// NaN colour, or a mesh over the limits.
///
/// # Safety
/// `vertices` is readable for `vertex_count` records and `indices` for `index_count` values; a
/// pointer may be null when its count is zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_canvas_renderer_geometry_write(
    world: u64,
    handle: u64,
    vertices: *const DisunityUiVertex,
    vertex_count: u32,
    indices: *const u32,
    index_count: u32,
) -> DisunityResult {
    if (vertex_count > 0 && vertices.is_null()) || (index_count > 0 && indices.is_null()) {
        return DisunityResult::invalid_argument();
    }
    let vertices: Vec<UiVertex> = if vertex_count == 0 {
        Vec::new()
    } else {
        // SAFETY: The caller guarantees `vertices` is readable for `vertex_count` records, and the check above rejects null for a nonzero count.
        unsafe { std::slice::from_raw_parts(vertices, vertex_count as usize) }
            .iter()
            .map(|&v| UiVertex::from(v))
            .collect()
    };
    let indices = if index_count == 0 {
        Vec::new()
    } else {
        // SAFETY: The caller guarantees `indices` is readable for `index_count` u32 values, and the check above rejects null for a nonzero count.
        unsafe { std::slice::from_raw_parts(indices, index_count as usize) }.to_vec()
    };
    update(world, handle, |_, renderer| {
        renderer.geometry = if vertices.is_empty() && indices.is_empty() {
            None
        } else {
            Some(Arc::new(
                UiGeometry::new(vertices, indices).map_err(WorldError::from)?,
            ))
        };
        Ok(())
    })
}

/// Sets both sampled textures atomically: the screen graphic and the explicit authored override.
/// For either pair, kind 0 names a stored player image, or identity 0 for no texture. Kind 1
/// names a render texture held by the world. An invalid pair leaves both textures unchanged.
#[unsafe(no_mangle)]
pub extern "C" fn disunity_canvas_renderer_texture_write(
    world: u64,
    handle: u64,
    identity: u64,
    kind: u32,
    authored_identity: u64,
    authored_kind: u32,
) -> DisunityResult {
    update(world, handle, |native, renderer| {
        let graphic = sampled_texture(native, identity, kind)?;
        let authored = sampled_texture(native, authored_identity, authored_kind)?;
        renderer.graphic_texture = graphic;
        renderer.authored_texture = authored;
        Ok(())
    })
}

fn sampled_texture(
    native: &World,
    identity: u64,
    kind: u32,
) -> Result<Option<UiTexture>, AbiError> {
    match kind {
        texture_kind::IMAGE if identity == 0 => Ok(None),
        texture_kind::IMAGE if identity >= FIRST_PLAYER_TEXTURE => {
            Ok(Some(UiTexture::Image(identity)))
        }
        texture_kind::IMAGE => {
            Err("a canvas renderer draws with a player texture identity or none".into())
        }
        texture_kind::TARGET => {
            let target = RenderTextureId::from_bits(identity);
            native.render_texture(target)?;
            Ok(Some(UiTexture::Target(target)))
        }
        _ => Err("a canvas renderer texture kind is 0 (image) or 1 (render texture)".into()),
    }
}

/// Reports the renderer's texture and mesh sizes and copies the vertices when `capacity` is
/// nonzero. A capacity below the vertex count is rejected.
///
/// # Safety
/// `info` is writable for one record; `vertices` is writable for `capacity` records, or null when
/// `capacity` is zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_canvas_renderer_geometry_read(
    world: u64,
    handle: u64,
    info: *mut DisunityUiGraphicInfo,
    vertices: *mut DisunityUiVertex,
    capacity: u32,
) -> DisunityResult {
    if info.is_null() || (capacity != 0 && vertices.is_null()) {
        return DisunityResult::invalid_argument();
    }
    mutate(world, |s| {
        let id = component(s, handle)?;
        let ComponentDesc::CanvasRenderer(renderer) = &s.native.component(id)?.desc else {
            return Err("component is not a CanvasRenderer".into());
        };
        let mesh = renderer.geometry.as_deref();
        let held = mesh.map_or(0, |m| m.vertices().len());
        let (texture, texture_kind) = match renderer.graphic_texture {
            None => (0, texture_kind::IMAGE),
            Some(UiTexture::Image(id) | UiTexture::Coverage(id)) => (id, texture_kind::IMAGE),
            Some(UiTexture::Target(id)) => (id.to_bits(), texture_kind::TARGET),
        };
        let value = DisunityUiGraphicInfo {
            texture,
            texture_kind,
            padding: 0,
            vertex_count: u32::try_from(held).map_err(|_| "vertex count overflow")?,
            index_count: u32::try_from(mesh.map_or(0, |m| m.indices().len()))
                .map_err(|_| "index count overflow")?,
        };
        // SAFETY: The caller guarantees `info` is writable for one record, and the initial check rejects null.
        unsafe { *info = value };
        if capacity == 0 {
            return Ok(());
        }
        if (capacity as usize) < held {
            return Err("canvas renderer vertex copy capacity is too small".into());
        }
        for (index, vertex) in mesh.iter().flat_map(|m| m.vertices()).enumerate() {
            // SAFETY: The capacity check proves `vertices` fits every held vertex, the initial check rejects null for positive capacity, and the mesh remains borrowed for the loop.
            unsafe { vertices.add(index).write(DisunityUiVertex::from(*vertex)) };
        }
        Ok(())
    })
}
