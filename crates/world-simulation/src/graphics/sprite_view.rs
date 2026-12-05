//! The Simple `SpriteRenderer` draw captured for authored camera lists.
use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{Mat4, UVec2};

use super::{
    MAIN_TEXTURE, PropertyValue, RendererMesh, RendererView, ShaderProperties, TextureRef,
    TextureSlot, UiExtraUv, UiGeometry, UiVertex,
};
use crate::presentation::{Sprite, SpritePlacement, SpriteRenderer};
use crate::shadows::CASTS_NO_SHADOW;
use crate::{ComponentSnapshot, World, WorldError};

pub(super) fn view(
    world: &World,
    component: &ComponentSnapshot,
    renderer: &SpriteRenderer,
    placement: Mat4,
) -> Result<RendererView, WorldError> {
    let sprite = renderer
        .authored_sprite()
        .expect("captured authored sprite");
    let geometry = geometry(sprite, renderer.flip_x, renderer.flip_y)?;
    let mut block = ShaderProperties::default();
    block.set(PropertyValue::Texture(
        MAIN_TEXTURE.into(),
        TextureSlot {
            texture: TextureRef::Asset(sprite.texture),
            ..TextureSlot::default()
        },
    ))?;
    Ok(RendererView {
        local_to_world: placement.to_cols_array(),
        mesh: RendererMesh::Generated {
            component: component.handle,
            geometry: Arc::new(geometry),
            tint: renderer.color,
            sort_origin: placement.w_axis.truncate().to_array(),
        },
        layer: u32::from(world.object_layer(component.object)?),
        rendering_layer_mask: renderer.rendering_layer_mask,
        shadow_casting_mode: CASTS_NO_SHADOW,
        materials: vec![renderer.material.filter(|id| world.material(*id).is_ok())],
        render_queue: None,
        sorting_layer: renderer.sorting_layer,
        sorting_order: renderer.sorting_order,
        property_block: None,
        slot_blocks: BTreeMap::from([(0, block)]),
    })
}

fn geometry(sprite: Sprite, flip_x: bool, flip_y: bool) -> Result<UiGeometry, WorldError> {
    let [x, y, w, h] = sprite.rect;
    let (original, offset) = match sprite.placement {
        SpritePlacement::Trimmed { size, offset } => (size, offset),
        _ => ([w, h], [0.; 2]),
    };
    let [px, py] = sprite.pivot;
    let left = offset[0] - px * original[0];
    let bottom = offset[1] - py * original[1];
    let sx = if flip_x { -1. } else { 1. } / sprite.pixels_per_unit;
    let sy = if flip_y { -1. } else { 1. } / sprite.pixels_per_unit;
    let [tw, th] = UVec2::from_array(sprite.texture_size).as_vec2().to_array();
    let vertices = [[0., 0.], [w, 0.], [w, h], [0., h]].map(|[dx, dy]| UiVertex {
        position: [(left + dx) * sx, (bottom + dy) * sy, 0.],
        normal: [0., 0., -1.],
        uv: [(x + dx) / tw, (y + dy) / th],
        color: [1.; 4],
        extra_uv: UiExtraUv::default(),
    });
    // Keep the -Z front face when exactly one axis is reflected.
    let indices = if flip_x ^ flip_y {
        [0, 1, 2, 0, 2, 3]
    } else {
        [0, 2, 1, 0, 3, 2]
    };
    UiGeometry::new(vertices.into(), indices.into()).map_err(WorldError::Ui)
}
