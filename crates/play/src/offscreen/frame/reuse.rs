//! Keeps the mapping of each renderer from one update to the next. Almost every renderer of a
//! frame is the one the update before drew, at most moved. A renderer whose view, mesh, slots and
//! texture readings are unchanged keeps its mapped layers and recomputes only its per-draw values.

use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_program::ids::{MaterialId, MeshId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::frame::Renderer;
use worldrunner_world_simulation::graphics::RendererView;

use super::drain::Slots;
use super::{Mapper, RendererSkip};
use crate::offscreen::properties::{Reading, TextureNotes, readings};

/// What a renderer's mapping holds apart from its place in the world.
pub(super) struct RendererParts {
    pub(super) mesh: MeshId,
    pub(super) materials: Arc<Vec<MaterialId>>,
    pub(super) block: PropertyLayer,
    pub(super) slot_blocks: BTreeMap<usize, PropertyLayer>,
    pub(super) notes: TextureNotes,
}

/// The mapping of one view and the readings it was made from.
pub(super) struct Cached {
    view: RendererView,
    parts: RendererParts,
    readings: Vec<Reading>,
}

/// Whether `a` and `b` are the same renderer, apart from where it stands. Every field is named so
/// that one added to the view has to be sorted into one side or the other.
fn same_but_placement(a: &RendererView, b: &RendererView) -> bool {
    let RendererView {
        local_to_world: _,
        mesh,
        layer,
        rendering_layer_mask,
        shadow_casting_mode,
        materials,
        render_queue,
        sorting_layer,
        sorting_order,
        property_block,
        slot_blocks,
    } = a;
    *mesh == b.mesh
        && *layer == b.layer
        && *rendering_layer_mask == b.rendering_layer_mask
        && *shadow_casting_mode == b.shadow_casting_mode
        && *materials == b.materials
        && *render_queue == b.render_queue
        && *sorting_layer == b.sorting_layer
        && *sorting_order == b.sorting_order
        && *property_block == b.property_block
        && *slot_blocks == b.slot_blocks
}

impl<'a> Mapper<'a> {
    /// The renderer of `view`, from its entry in the cache when nothing it was mapped from has
    /// changed, and mapped afresh (and remembered) otherwise.
    pub(super) fn reused_renderer(
        &mut self,
        entry: Option<&mut Option<Cached>>,
        view: &'a RendererView,
    ) -> Result<Renderer, RendererSkip> {
        let Some(entry) = entry else {
            #[cfg(test)]
            {
                self.report.renderer_remaps += 1;
            }
            return self.renderer(view);
        };
        if let Some(known) = entry.as_mut()
            && let Some(renderer) = self.reuse(known, view)
        {
            return Ok(renderer);
        }
        *entry = None;
        #[cfg(test)]
        {
            self.report.renderer_remaps += 1;
        }
        let parts = self.renderer_parts(view)?;
        self.textures.apply_notes(&parts.notes);
        let mut probe = self.textures.without_notes();
        let held = readings(view.blocks(), &mut probe);
        let renderer = self.renderer_of(
            view,
            (parts.mesh, Arc::clone(&parts.materials)),
            (parts.block.clone(), parts.slot_blocks.clone()),
        );
        *entry = Some(Cached {
            view: view.clone(),
            parts,
            readings: held,
        });
        Ok(renderer)
    }

    /// The renderer `known` maps, when `view` is the same renderer and the mesh, material slots
    /// and textures its blocks name resolve as they did. The side effects of mapping it are
    /// repeated: each slot's material is bound, and its blocks note their textures.
    fn reuse(&mut self, known: &mut Cached, view: &'a RendererView) -> Option<Renderer> {
        if !same_but_placement(&known.view, view) {
            return None;
        }
        let mesh = self.renderer_mesh(view)?;
        if mesh != known.parts.mesh {
            return None;
        }
        let mut slots = self
            .map_slots(Slots {
                mesh,
                materials: &view.materials,
                queue: view.render_queue,
            })
            .ok()?;
        let same = slots == *known.parts.materials;
        slots.clear();
        self.storage.slots.push(slots);
        if !same {
            return None;
        }
        let mut probe = self.textures.without_notes();
        if readings(view.blocks(), &mut probe) != known.readings {
            return None;
        }
        self.textures.apply_notes(&known.parts.notes);
        known.view.local_to_world = view.local_to_world;
        Some(self.renderer_of(
            view,
            (mesh, Arc::clone(&known.parts.materials)),
            (known.parts.block.clone(), known.parts.slot_blocks.clone()),
        ))
    }
}
