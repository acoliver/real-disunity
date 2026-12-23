//! The names render-program's offscreen frame uses for the world's resources.
//!
//! The world's ids are 64-bit values of their own. Shaders and materials keep them. One texture
//! name space holds render textures and the textures the player stored, so render textures take
//! the top bit and a stored texture whose identity already has it cannot be named.

use worldrunner_render_program::ids::{MaterialId, MeshId, RendererId, ShaderId, TextureId};
use worldrunner_world_simulation::graphics::{
    MaterialId as WorldMaterialId, RenderTextureId, ShaderId as WorldShaderId,
};

/// Set in the id of every render texture, never in a stored texture's.
const RENDER_TEXTURE: u64 = 1 << 63;
/// The names of the default textures: the last sixteen below the render texture bit, which no
/// stored texture takes.
const DEFAULT_TEXTURES: u64 = RENDER_TEXTURE - 16;
/// Play moves the top 12 world generation bits to bits 16 through 27, just above the
/// world's 16-bit slot and below the probe variant field.
const WORLD_GENERATION_HIGH: u64 = u64::MAX << PROBE_VARIANT_SHIFT;
const WORLD_GENERATION_SHIFT: u32 = PROBE_VARIANT_SHIFT - 16;
/// Set in both private UI slots. Their generation is 1, so no bits move on encoding.
const PRIVATE_UI_SLOT: u64 = 1 << 31;
/// Set, with the render texture bit, in the id of a temporary render texture: one that a command
/// buffer allocates under a property name id.
const TEMPORARY: u64 = 1 << 61;
/// The allocations of one name id that an id tells apart: the bits between the name id and
/// [`TEMPORARY`].
const TEMPORARY_ALLOCATIONS: u64 = (1 << 29) - 1;
/// Set in the id of the scratch copy of a render texture that a test render draws into.
const PROBE_SCRATCH: u64 = 1 << 62;
/// Where the variant field of a probe scratch id starts, above the base texture payload.
/// A zero field is the render as declared.
const PROBE_VARIANT_SHIFT: u32 = 52;
/// Set, with the render texture bit, in the screen texture id.
const SCREEN: u64 = 1 << 60;
/// Set in the private GPU copies retained for a drained camera list.
const UI_SNAPSHOT: u64 = 1 << 59;
/// Set in the id of a renderer that a mesh draw makes.
const MESH_DRAW: u64 = 1 << 63;
/// Set in the id of a material made from a world material and a renderer's own render queue.
const QUEUED_MATERIAL: u64 = 1 << 63;

#[must_use]
pub fn shader(id: WorldShaderId) -> ShaderId {
    ShaderId(id.to_bits())
}

/// The material of a world material. A world material id never has the top bit.
#[must_use]
pub fn material(id: WorldMaterialId) -> MaterialId {
    MaterialId(id.to_bits() & !QUEUED_MATERIAL)
}

/// The `variant`-th material of the frame that is a world material with a render queue of a
/// renderer's own.
#[must_use]
pub fn queued_material(variant: u32) -> MaterialId {
    MaterialId(QUEUED_MATERIAL | u64::from(variant))
}

/// The number of a queued material made by [`queued_material`], or `None` for any other id.
#[must_use]
pub fn queued_variant(id: MaterialId) -> Option<u32> {
    if id.0 & QUEUED_MATERIAL == 0 {
        return None;
    }
    u32::try_from(id.0 & !QUEUED_MATERIAL).ok()
}

/// Encodes a world render texture or a private UI render texture for the frame.
#[must_use]
pub fn render_texture(id: RenderTextureId) -> TextureId {
    let bits = id.to_bits();
    let high = (bits & WORLD_GENERATION_HIGH) >> WORLD_GENERATION_SHIFT;
    TextureId(RENDER_TEXTURE | (bits & !WORLD_GENERATION_HIGH) | high)
}

/// The temporary render texture that the `allocation`-th allocation of the property name id
/// `name_id` in a frame makes, counted from 0. Frames that make the same allocations name the same
/// textures, so a frame keeps the storage of the last one's.
#[must_use]
pub fn temporary(name_id: i32, allocation: u32) -> TextureId {
    let name = u64::from(name_id.cast_unsigned());
    let count = u64::from(allocation) & TEMPORARY_ALLOCATIONS;
    TextureId(RENDER_TEXTURE | TEMPORARY | (count << 32) | name)
}

/// The texture of the screen, which a `CameraTarget` with no camera texture draws into. It has a
/// colour format and depth bits, so its colour is what is shown and read back and its own depth
/// buffer serves a draw that names it as the depth target, as a camera's render texture does.
#[must_use]
pub fn screen_color() -> TextureId {
    TextureId(RENDER_TEXTURE | SCREEN)
}

/// Whether `id` names the screen's texture.
#[must_use]
pub fn is_screen(id: TextureId) -> bool {
    id == screen_color()
}

/// Whether `id` names a temporary render texture.
#[must_use]
pub fn is_temporary(id: TextureId) -> bool {
    id.0 & RENDER_TEXTURE != 0 && id.0 & TEMPORARY != 0 && id.0 & PROBE_SCRATCH == 0
}

pub(super) fn ui_snapshot(index: u64) -> TextureId {
    assert!(index < UI_SNAPSHOT);
    TextureId(RENDER_TEXTURE | UI_SNAPSHOT | index)
}

pub(super) fn is_ui_snapshot(id: TextureId) -> bool {
    id.0 & (RENDER_TEXTURE | PROBE_SCRATCH | TEMPORARY | SCREEN | UI_SNAPSHOT)
        == RENDER_TEXTURE | UI_SNAPSHOT
}

/// The scratch copy a test render of the render texture `id` draws into.
#[must_use]
pub fn probe_scratch(id: TextureId) -> TextureId {
    TextureId(id.0 | PROBE_SCRATCH)
}

/// The scratch copy that the `variant`-th changed test render (counted from 0) of the render
/// texture `id` draws into, which differs from [`probe_scratch`] and from every other variant's.
#[must_use]
pub fn probe_variant(id: TextureId, variant: u8) -> TextureId {
    TextureId(probe_scratch(id).0 | ((u64::from(variant) + 1) << PROBE_VARIANT_SHIFT))
}

/// Whether `id` names a scratch copy.
#[must_use]
pub fn is_probe_scratch(id: TextureId) -> bool {
    id.0 & PROBE_SCRATCH != 0 && id.0 & RENDER_TEXTURE != 0
}

/// The name of a texture the player stored, or `None` when its identity is one a render texture
/// would share.
#[must_use]
pub fn stored_texture(identity: u64) -> Option<TextureId> {
    (identity < DEFAULT_TEXTURES).then_some(TextureId(identity))
}

pub(super) fn stored_texture_of(id: TextureId) -> Option<u64> {
    (id.0 < DEFAULT_TEXTURES).then_some(id.0)
}

/// The name of the `index`-th default texture, below 16.
#[must_use]
pub fn default_texture(index: u64) -> TextureId {
    TextureId(DEFAULT_TEXTURES + index.min(15))
}

/// The renderer a mesh draw of the frame makes for itself, counted from 0. The renderers of the
/// snapshot are numbered by their index, from 0 as well, so these take the top bit.
#[must_use]
pub fn mesh_draw_renderer(number: u64) -> RendererId {
    RendererId(MESH_DRAW | number)
}

/// Whether `id` names a renderer made by a mesh draw.
#[must_use]
pub fn is_mesh_draw_renderer(id: RendererId) -> bool {
    id.0 & MESH_DRAW != 0
}

#[must_use]
pub fn mesh(identity: u64) -> MeshId {
    MeshId(identity)
}

/// Generated renderers allocate ids below the atlas-run range and far below the blit mesh.
pub(super) const GENERATED_MESH_START: u64 = 1 << 61;
const GENERATED_MESH_END: u64 = 1 << 62;

pub(super) fn generated_mesh_id(next: u64) -> Option<u64> {
    (GENERATED_MESH_START..GENERATED_MESH_END)
        .contains(&next)
        .then_some(next)
}

/// Neither a stored mesh nor an explicit mesh draw may name a generated upload.
pub(super) fn asset_mesh_id(id: u64) -> Option<u64> {
    generated_mesh_id(id).is_none().then_some(id)
}

/// Decodes a world or private UI render texture id. Other texture names return `None`.
#[must_use]
pub fn render_texture_of(id: TextureId) -> Option<RenderTextureId> {
    if id.0 & WORLD_GENERATION_HIGH != RENDER_TEXTURE {
        return None;
    }
    let bits = id.0 & !RENDER_TEXTURE;
    let bits = if bits & PRIVATE_UI_SLOT == 0 {
        let mask = WORLD_GENERATION_HIGH >> WORLD_GENERATION_SHIFT;
        (bits & !mask) | ((bits & mask) << WORLD_GENERATION_SHIFT)
    } else {
        bits
    };
    Some(RenderTextureId::from_bits(bits))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::offscreen::ui_frame::{atlas_id, scratch_id};

    #[test]
    fn world_generations_roundtrip_below_reserved_bits() {
        let snapshot = ui_snapshot(0);
        assert_ne!(
            render_texture(RenderTextureId::from_bits(1 << 59)),
            snapshot
        );
        assert_eq!(render_texture_of(snapshot), None);

        for generation in [
            1,
            (1 << 20) - 1,
            1 << 20,
            1 << 27,
            1 << 28,
            1 << 29,
            1 << 30,
            1 << 31,
            u32::MAX,
        ] {
            for slot in [0, u16::MAX] {
                let bits = (u64::from(generation) << 32) | u64::from(slot);
                let world_id = RenderTextureId::from_bits(bits);
                let id = render_texture(world_id);
                assert_eq!(render_texture_of(id), Some(world_id));
                assert!((id.0 & !RENDER_TEXTURE) < (1 << 52), "{world_id:?}");
                if generation < 1 << 20 {
                    assert_eq!(id, TextureId(RENDER_TEXTURE | bits));
                }
            }
        }
    }

    #[test]
    fn probe_variants_are_distinct_for_high_world_generations() {
        let mut names = BTreeSet::new();
        for generation in [1_u64, 1 << 20, u64::from(u32::MAX)] {
            let id = render_texture(RenderTextureId::from_bits(generation << 32));
            assert!(names.insert(probe_scratch(id)));
            for variant in 0..=u8::MAX {
                let copy = probe_variant(id, variant);
                assert!(
                    names.insert(copy),
                    "generation {generation}, variant {variant}"
                );
                assert_eq!(render_texture_of(copy), None);
            }
        }
    }

    #[test]
    fn private_ui_render_textures_roundtrip() {
        let [atlas, scratch] = [atlas_id(), scratch_id()].map(render_texture);
        assert_ne!(atlas, scratch);
        assert_eq!(render_texture_of(atlas), Some(atlas_id()));
        assert_eq!(render_texture_of(scratch), Some(scratch_id()));
    }
}
