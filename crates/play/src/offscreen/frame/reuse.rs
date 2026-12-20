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
use crate::offscreen::light_data::lit_draw_layer;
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
pub(in crate::offscreen) struct Cached {
    view: RendererView,
    /// The snapshot revision of `view`, or `None` when the snapshot carried no
    /// revision for this renderer (hand-built snapshots in tests).
    revision: Option<u64>,
    parts: RendererParts,
    readings: Vec<Reading>,
    drawn: Drawn,
    /// The revision of the `Renderer` this entry last produced. Kept only when
    /// every part and the per-draw layer are reused unchanged; a rebuild of any
    /// of them takes the next revision from the storage.
    produced_revision: u64,
}

/// Everything a renderer's per-draw layer is made from. The matrix is kept as bits so that a
/// matrix that differs only in a signed zero or a NaN payload counts as moved. `lit` is the light
/// factor the cameras agreed on, not a stamp of the lights or cameras, so a change to either that
/// alters the factor alters the key and one that does not leaves it.
#[derive(PartialEq, Eq)]
struct DrawInputs {
    local_to_world: [u32; 16],
    layer: u32,
    rendering_layer_mask: u32,
    lit: Option<bool>,
}

/// A renderer's per-draw layer and the inputs it was built from.
struct Drawn {
    inputs: DrawInputs,
    values: PropertyLayer,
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
    pub(in crate::offscreen) fn reused_renderer(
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
        let drawn = self.drawn(view);
        let revision = self.storage.next_revision();
        let renderer = Self::renderer_of(
            view,
            revision,
            (parts.mesh, Arc::clone(&parts.materials)),
            (parts.block.clone(), parts.slot_blocks.clone()),
            drawn.values.clone(),
        );
        *entry = Some(Cached {
            view: view.clone(),
            revision: self.snapshot_revision_of(view),
            parts,
            readings: held,
            drawn,
            produced_revision: revision,
        });
        Ok(renderer)
    }

    /// Whether `view` has the cached revision. Equal revisions identify equal view content;
    /// snapshots without revisions use the full view comparison.
    fn revision_matches(&self, known: &Cached, view: &RendererView) -> bool {
        known
            .revision
            .is_some_and(|held| Some(held) == self.snapshot_revision_of(view))
    }
    /// so a revision lookup needs the view's index; callers pass the
    /// current view only when the entry was taken from that index.
    fn snapshot_revision_of(&self, view: &RendererView) -> Option<u64> {
        self.snapshot
            .renderers
            .iter()
            .position(|held| std::ptr::eq(held, view))
            .and_then(|index| self.snapshot.renderer_revisions.get(index).copied())
    }

    /// The renderer `known` maps, when `view` is the same renderer and the mesh, material slots
    /// and textures its blocks name resolve as they did. The side effects of mapping it are
    /// repeated: each slot's material is bound, and its blocks note their textures.
    fn reuse(&mut self, known: &mut Cached, view: &'a RendererView) -> Option<Renderer> {
        if !self.revision_matches(known, view) && !same_but_placement(&known.view, view) {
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
        let mut local = self.textures.without_notes();
        let block = view
            .property_block
            .as_ref()
            .map_or_else(PropertyLayer::default, |block| {
                crate::offscreen::properties::layer(block, &mut local)
            });
        let slot_blocks = crate::offscreen::properties::slot_layers(
            &view.slot_blocks,
            known.parts.materials.len(),
            &mut local,
        );
        let parts_unchanged = block == known.parts.block && slot_blocks == known.parts.slot_blocks;
        self.textures.apply_notes(&local.into_notes());
        if !parts_unchanged {
            return None;
        }
        known.view.local_to_world = view.local_to_world;
        let inputs = self.draw_inputs(view);
        let revision = if known.drawn.inputs != inputs {
            #[cfg(test)]
            self.count_renderer_draw();
            known.drawn = Self::build_drawn(view, inputs);
            self.storage.next_revision()
        } else {
            known.produced_revision
        };
        known.produced_revision = revision;
        Some(Self::renderer_of(
            view,
            revision,
            (mesh, Arc::clone(&known.parts.materials)),
            (known.parts.block.clone(), known.parts.slot_blocks.clone()),
            known.drawn.values.clone(),
        ))
    }

    /// What the per-draw layer of `view`'s renderer is made from under the frame's cameras and
    /// lights.
    fn draw_inputs(&self, view: &RendererView) -> DrawInputs {
        DrawInputs {
            local_to_world: view.local_to_world.map(f32::to_bits),
            layer: view.layer,
            rendering_layer_mask: view.rendering_layer_mask,
            lit: self.cameras_agree_on(view.layer, view.rendering_layer_mask),
        }
    }

    fn drawn(&self, view: &RendererView) -> Drawn {
        #[cfg(test)]
        self.count_renderer_draw();
        Self::build_drawn(view, self.draw_inputs(view))
    }

    fn build_drawn(view: &RendererView, inputs: DrawInputs) -> Drawn {
        let values = lit_draw_layer(&view.local_to_world, inputs.lit);
        Drawn { inputs, values }
    }
}
