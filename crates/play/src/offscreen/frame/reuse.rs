//! Keeps the mapping of each renderer from one update to the next. Almost every renderer of a
//! frame is the one the update before drew, at most moved. A renderer whose view, mesh, slots and
//! texture readings are unchanged keeps its mapped layers and recomputes only its per-draw values.

use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_program::ids::{MaterialId, MeshId, RendererId};
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_world_simulation::graphics::RendererView;

use super::drain::Slots;
use super::{Mapper, RendererSkip};
use crate::offscreen::light_data::lit_draw_layer;
use crate::offscreen::properties::{Reading, TextureNotes, readings};
use crate::offscreen::report::Report;

/// What a renderer's mapping holds apart from its place in the world.
pub(super) struct RendererParts {
    pub(super) mesh: MeshId,
    pub(super) materials: Arc<Vec<MaterialId>>,
    pub(super) block: Arc<PropertyLayer>,
    pub(super) slot_blocks: Arc<BTreeMap<usize, PropertyLayer>>,
    pub(super) notes: TextureNotes,
}

/// The mapping of one view and the readings it was made from.
pub(in crate::offscreen) struct Cached {
    view: RendererView,
    parts: RendererParts,
    readings: Vec<Reading>,
    drawn: Drawn,
    revision: Option<u64>,
    produced_revision: u64,
    /// The epoch of the slot ids the list names were numbered in.
    epoch: u64,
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
    values: Arc<PropertyLayer>,
}

/// Why a renderer was mapped from scratch instead of reused.
enum Remap {
    /// The cache held no mapping of it.
    New,
    View,
    Mesh,
    Slots,
    Readings,
}

impl Remap {
    /// The report's count of this reason.
    fn count(self, report: &mut Report) -> &mut usize {
        match self {
            Self::New => &mut report.remap_new,
            Self::View => &mut report.remap_view,
            Self::Mesh => &mut report.remap_mesh,
            Self::Slots => &mut report.remap_slots,
            Self::Readings => &mut report.remap_readings,
        }
    }
}

/// Whether `a` and `b` are the same renderer, apart from where it stands. Every field is named so
/// that one added to the view has to be sorted into one side or the other.
fn same_but_placement(a: &RendererView, b: &RendererView) -> bool {
    let RendererView {
        local_to_world: _,
        group_origin: _,
        // The id a renderer is drawn under comes from its component, so a mapping is the same
        // whichever component's view it is applied to.
        component: _,
        mesh,
        layer,
        rendering_layer_mask,
        shadow_casting_mode,
        materials,
        render_queue,
        sorting_layer,
        sorting_order,
        sort_key,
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
        && *sort_key == b.sort_key
        && *property_block == b.property_block
        && *slot_blocks == b.slot_blocks
}

impl<'a> Mapper<'a> {
    /// The renderer of `view`, from its entry in the cache when nothing it was mapped from has
    /// changed, and mapped afresh (and remembered) otherwise.
    pub(in crate::offscreen) fn reused_renderer(
        &mut self,
        entry: Option<&mut Option<Cached>>,
        id: RendererId,
        view: &'a RendererView,
    ) -> Result<(), RendererSkip> {
        let Some(entry) = entry else {
            self.report.renderer_remaps += 1;
            self.report.remap_new += 1;
            let renderer = self.renderer(view)?;
            self.insert_renderer(id, renderer);
            return Ok(());
        };
        let reason = match entry.as_mut() {
            Some(known) => match self.reuse(known, id, view) {
                Ok(()) => {
                    self.report.renderers_reused += 1;
                    return Ok(());
                }
                Err(reason) => reason,
            },
            None => Remap::New,
        };
        *entry = None;
        self.report.renderer_remaps += 1;
        *reason.count(&mut self.report) += 1;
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
            (Arc::clone(&parts.block), Arc::clone(&parts.slot_blocks)),
            Arc::clone(&drawn.values),
        );
        *entry = Some(Cached {
            view: view.clone(),
            parts,
            readings: held,
            drawn,
            revision: self.snapshot_revision_of(view),
            produced_revision: revision,
            epoch: self.storage.kept.epoch(),
        });
        self.insert_renderer(id, renderer);
        Ok(())
    }

    /// Puts the renderer `known` maps into the frame as renderer `id`, when `view` is the same
    /// renderer and the mesh, material slots and textures its blocks name resolve as they did.
    /// The side effects of mapping it are repeated: each slot's material is bound, and its blocks
    /// note their textures. A frame that already holds this very mapping under `id` keeps it.
    fn reuse(
        &mut self,
        known: &mut Cached,
        id: RendererId,
        view: &'a RendererView,
    ) -> Result<(), Remap> {
        let view_revision = self.snapshot_revision_of(view);
        let same_revision = known.view.component == view.component
            && known.revision.is_some()
            && known.revision == view_revision;
        if !same_revision && !same_but_placement(&known.view, view) {
            return Err(Remap::View);
        }
        let mesh = self.renderer_mesh(view).ok_or(Remap::Mesh)?;
        if mesh != known.parts.mesh {
            return Err(Remap::Mesh);
        }
        let slots = Slots {
            mesh,
            materials: &view.materials,
            queue: view.render_queue,
        };
        if self.keep_slots(known.epoch, &known.parts.materials) {
            self.report.slots_kept += 1;
        } else {
            self.report.slot_checks += 1;
            if !self.slots_match(slots, &known.parts.materials) {
                return Err(Remap::Slots);
            }
            known.epoch = self.storage.kept.epoch();
        }
        let mut probe = self.textures.without_notes();
        if readings(view.blocks(), &mut probe) != known.readings {
            return Err(Remap::Readings);
        }
        self.place_kept(known, id, view, view_revision);
        Ok(())
    }

    /// Puts the mapping `known` holds into the frame as renderer `id`, with the per-draw layer
    /// that `view` needs now.
    fn place_kept(
        &mut self,
        known: &mut Cached,
        id: RendererId,
        view: &RendererView,
        view_revision: Option<u64>,
    ) {
        self.textures.apply_notes(&known.parts.notes);
        known.view.component = view.component;
        known.view.local_to_world = view.local_to_world;
        known.view.group_origin = view.group_origin;
        let inputs = self.draw_inputs(view);
        let revision = if known.drawn.inputs == inputs {
            known.produced_revision
        } else {
            self.count_renderer_draw();
            known.drawn = Self::build_drawn(view, inputs);
            self.storage.next_revision()
        };
        known.produced_revision = revision;
        known.revision = view_revision;
        if self.frame_holds(id, known, view.layer) {
            self.storage.renderers_written.insert(id);
            return;
        }
        let renderer = Self::renderer_of(
            view,
            revision,
            (known.parts.mesh, Arc::clone(&known.parts.materials)),
            (
                Arc::clone(&known.parts.block),
                Arc::clone(&known.parts.slot_blocks),
            ),
            Arc::clone(&known.drawn.values),
        );
        self.insert_renderer(id, renderer);
    }

    fn snapshot_revision_of(&self, view: &RendererView) -> Option<u64> {
        self.snapshot
            .renderers
            .iter()
            .position(|held| std::ptr::eq(held, view))
            .and_then(|index| self.snapshot.renderer_revisions.get(index).copied())
    }

    /// Whether `list`, made in `epoch`, is still the list its slots map to, which binds the
    /// materials it names as mapping the slots would. A list the update has walked is not walked
    /// again.
    fn keep_slots(&mut self, epoch: u64, list: &Arc<Vec<MaterialId>>) -> bool {
        if !self.storage.kept.lists_valid(epoch) {
            return false;
        }
        if !self.storage.kept.walk(list) {
            return true;
        }
        for &named in list.iter() {
            if self.storage.materials_written.contains(&named) {
                continue;
            }
            let bound = self
                .storage
                .kept
                .pair_of(named)
                .and_then(|(id, queue)| self.material(id, queue).ok());
            if bound != Some(named) {
                self.storage.kept.unwalk(list);
                return false;
            }
        }
        true
    }

    /// Whether the frame's entry for `id` is the mapping `known` holds, sharing every layer.
    fn frame_holds(&self, id: RendererId, known: &Cached, layer: u32) -> bool {
        self.frame.renderers.get(&id).is_some_and(|held| {
            held.mesh == known.parts.mesh
                && held.layer == layer
                && Arc::ptr_eq(&held.materials, &known.parts.materials)
                && Arc::ptr_eq(&held.block, &known.parts.block)
                && Arc::ptr_eq(&held.slot_blocks, &known.parts.slot_blocks)
                && Arc::ptr_eq(&held.per_draw, &known.drawn.values)
        })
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
        self.count_renderer_draw();
        Self::build_drawn(view, self.draw_inputs(view))
    }

    fn build_drawn(view: &RendererView, inputs: DrawInputs) -> Drawn {
        let values = Arc::new(lit_draw_layer(&view.local_to_world, inputs.lit));
        Drawn { inputs, values }
    }
}
