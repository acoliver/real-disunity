//! The mesh renderers a frame shows, for a host that draws 3D objects next to the sprites.
use std::{collections::BTreeMap, sync::Arc};

use glam::Mat4;

use super::extraction::{ScreenCamera, view_basis};
use crate::graphics::draw_placement::DrawPlacement;
use crate::graphics::{
    BASE_COLOR, MAIN_COLOR, MAIN_TEXTURE, MaterialId, ShaderProperties, TextureRef,
};
use crate::shadows::SHADOWS_ONLY;
use crate::{
    ComponentDesc, ComponentSnapshot, DrawnMaterial, MeshRenderer, ObjectHandle, World, WorldError,
};

mod cache;
pub(crate) use cache::MeshObjectCache;

/// One mesh renderer a frame shows.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshObject {
    pub object: ObjectHandle,
    /// Column-major matrix from the mesh's own coordinates to the frame's view basis, the basis
    /// the camera pose is in.
    pub local_to_world: [f32; 16],
    /// The renderer identity of the mesh contents, the one the host reads them by.
    pub mesh: u64,
    /// What each material slot draws with, one per material the renderer holds. A slot with a
    /// live material draws with that material's current colour and main texture, as the slot's
    /// own property block and then the renderer's property block override them; any other slot
    /// draws white with no texture.
    /// Shared, so a reader that copies the row out copies no slots.
    pub slots: std::sync::Arc<[DrawnMaterial]>,
    /// The layer of the renderer's object, which a camera's culling mask tests.
    pub layer: u32,
    /// The world material of each slot, one per slot in the order of `slots`. A slot has none
    /// when it never had one or its material was destroyed.
    pub materials: Vec<Option<MaterialId>>,
    /// The render queue that replaces the materials' queues for this renderer, when it has one.
    pub render_queue: Option<i32>,
    /// The shader values that override the materials' for this renderer, as a property block
    /// does.
    pub property_block: Option<ShaderProperties>,
    /// The shader values that override one slot's material, by slot index, above `property_block`.
    pub slot_blocks: BTreeMap<u32, ShaderProperties>,
}

/// Lists, in component order, every enabled mesh renderer on an active object whose mesh filter
/// names a mesh the host has contents for and whose layer the presented camera's culling mask
/// admits (every layer when no camera is presented). A renderer with `force_rendering_off` is
/// left out, and so is one whose shadow casting mode is `ShadowsOnly`, which draws nothing
/// visible, and a particle renderer, which draws from data no mesh holds. A mesh renderer draws its
/// mesh filter's mesh at its own matrix. A skinned renderer draws the mesh it names in its bind pose
/// where its root bone puts it, and is left out when its skin names no root bone that is in the
/// world.
pub fn extract_mesh_objects(world: &World) -> Result<Vec<MeshObject>, WorldError> {
    Ok(extract_mesh_objects_in(&ScreenCamera::new(world))?
        .into_iter()
        .map(Arc::unwrap_or_clone)
        .collect())
}

pub(super) fn extract_mesh_objects_in(
    screen: &ScreenCamera<'_>,
) -> Result<Vec<Arc<MeshObject>>, WorldError> {
    let mask = screen
        .selected()?
        .map_or(u32::MAX, |selected| selected.camera.culling_mask);
    let world = screen.world;
    let mut extraction = MeshExtraction::new(world, mask);
    // Staged edits have no committed events. Interpolated poses can change with the clock
    // alone. Neither observation can populate the committed cache.
    if world.staging.is_some() || world.has_step_poses() {
        return Ok(extraction.read_all()?.into_iter().map(Arc::new).collect());
    }
    let objects = world.mesh_objects.extract(&mut extraction)?;
    #[cfg(any(test, all(debug_assertions, feature = "verify-mesh-extraction")))]
    if verify_mesh_extraction() {
        let full = extraction.read_all()?;
        assert!(
            objects.iter().map(Arc::as_ref).eq(&full),
            "incremental mesh extraction diverged: cached {objects:?}, fresh {full:?}"
        );
    }
    Ok(objects)
}

#[cfg(any(test, all(debug_assertions, feature = "verify-mesh-extraction")))]
fn verify_mesh_extraction() -> bool {
    #[cfg(test)]
    if RECOMPUTED.get().is_some() {
        return false;
    }
    true
}

struct MeshExtraction<'a> {
    world: &'a World,
    mask: u32,
    basis: Mat4,
    placements: DrawPlacement,
}

impl<'a> MeshExtraction<'a> {
    fn new(world: &'a World, mask: u32) -> Self {
        Self {
            world,
            mask,
            basis: view_basis(),
            placements: DrawPlacement::new(),
        }
    }

    fn read_all(&self) -> Result<Vec<MeshObject>, WorldError> {
        let mut fresh = Self::new(self.world, self.mask);
        let mut objects = Vec::new();
        for (component, renderer) in renderers(self.world.published_components()) {
            objects.extend(fresh.entry(component.object, renderer)?);
        }
        Ok(objects)
    }

    fn entry(
        &mut self,
        object: ObjectHandle,
        renderer: &MeshRenderer,
    ) -> Result<Option<MeshObject>, WorldError> {
        #[cfg(test)]
        if let Some(count) = RECOMPUTED.get() {
            RECOMPUTED.set(Some(count + 1));
        }
        if !renderer.shows() || renderer.shadow_casting_mode == SHADOWS_ONLY {
            return Ok(None);
        }
        let world = self.world;
        let Some(mesh) = world.renderer_mesh(object, renderer) else {
            return Ok(None);
        };
        let Some(placement) = self.placements.mesh(world, object, renderer)? else {
            return Ok(None);
        };
        let layer = world.object(object)?.layer;
        if !world.active_in_hierarchy(object)? || self.mask & (1 << layer) == 0 {
            return Ok(None);
        }
        let (materials, slots) = drawn_slots(world, renderer);
        Ok(Some(MeshObject {
            object,
            local_to_world: (self.basis * placement).to_cols_array(),
            mesh,
            slots,
            layer: u32::from(layer),
            materials,
            render_queue: renderer.render_queue,
            property_block: renderer.property_block.clone(),
            slot_blocks: renderer.slot_blocks.clone(),
        }))
    }
}

fn renderers<'a>(
    components: impl Iterator<Item = &'a ComponentSnapshot>,
) -> impl Iterator<Item = (&'a ComponentSnapshot, &'a MeshRenderer)> {
    components.filter_map(|component| match &component.desc {
        ComponentDesc::MeshRenderer(renderer) => Some((component, renderer)),
        _ => None,
    })
}

fn drawn_slots(
    world: &World,
    renderer: &MeshRenderer,
) -> (Vec<Option<MaterialId>>, std::sync::Arc<[DrawnMaterial]>) {
    let materials: Vec<_> = (0..renderer.material_count as usize)
        .map(|slot| live_material(world, renderer.slot_materials.get(slot).copied().flatten()))
        .collect();
    let slots = materials
        .iter()
        .enumerate()
        .map(|(slot, material)| {
            let blocks = [
                u32::try_from(slot)
                    .ok()
                    .and_then(|slot| renderer.slot_blocks.get(&slot)),
                renderer.property_block.as_ref(),
            ];
            drawn_slot(world, *material, blocks)
        })
        .collect();
    (materials, slots)
}

fn live_material(world: &World, material: Option<MaterialId>) -> Option<MaterialId> {
    material.filter(|id| world.material(*id).is_ok())
}

/// What a slot draws with now. A slot with a live world material takes the colour and main
/// texture the slot's own block, the renderer's all-slot block (`blocks`, highest first) and the
/// material hold, in that order: `_Color` if there is one, else `_BaseColor`, else white, with
/// negative channels as 0; and the main texture's asset identity, 0 for a texture that is not an
/// asset. A slot with no live material draws white with no texture. The world never holds a
/// colour that is not finite, so none reaches the slot.
fn drawn_slot(
    world: &World,
    material: Option<MaterialId>,
    blocks: [Option<&ShaderProperties>; 2],
) -> DrawnMaterial {
    let Some(material) = material.and_then(|id| world.material(id).ok()) else {
        return DrawnMaterial::default();
    };
    let sets = [blocks[0], blocks[1], Some(&material.properties)];
    let color = sets
        .iter()
        .flatten()
        .find_map(|set| set.vector(MAIN_COLOR))
        .or_else(|| sets.iter().flatten().find_map(|set| set.vector(BASE_COLOR)))
        .unwrap_or([1.0; 4])
        .map(|channel| channel.max(0.0));
    let texture = match sets
        .iter()
        .flatten()
        .find_map(|set| set.texture(MAIN_TEXTURE))
        .map(|slot| slot.texture)
    {
        Some(TextureRef::Asset(identity)) => identity,
        _ => 0,
    };
    DrawnMaterial { color, texture }
}

#[cfg(test)]
std::thread_local! {
    static RECOMPUTED: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
#[path = "mesh_objects_tests.rs"]
mod tests;
