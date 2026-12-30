//! What the mesh draws of one update made, kept for the next. A script issues nearly the same
//! draws every update, so a draw whose inputs are unchanged shares the pass selectors and the
//! layers the update before built, and keeps the entry it already has in the frame. A draw
//! with any input that differs maps as an adapt that keeps nothing maps it.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

use rustc_hash::FxHashMap;
use worldrunner_render_program::ids::MeshId;
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::unity::offscreen::frame::Renderer;
use worldrunner_render_program::unity::shader::PassSelector;
use worldrunner_world_simulation::graphics::ShaderProperties;

use super::frame::Mapper;
use super::mesh_draw::MeshDraw;
use super::mesh_draw::RetainedMeshList;
use super::properties::{Reading, TextureNotes, layer, readings, readings_match};

/// The passes of a plan, each shared by every draw that runs it.
pub(super) type Passes = Arc<[Arc<PassSelector>]>;

/// The most draw keys remembered; a script that draws ever new meshes starts over past it.
const REMEMBERED_DRAWS: usize = 4096;

#[derive(Default)]
struct PassSets {
    indexed: Option<Passes>,
    tagged: HashMap<Vec<String>, Passes>,
}

/// What a draw's renderer was made from and the layers it was made into.
struct Drawn {
    source: Option<ShaderProperties>,
    readings: Vec<Reading>,
    notes: TextureNotes,
    block: Arc<PropertyLayer>,
    /// The matrix bits and light answer `per_draw` was made from.
    placed: Option<([u32; 16], bool)>,
    per_draw: Arc<PropertyLayer>,
}

impl Drawn {
    // A different draw can move into this ordinal. Shader inputs distinguish signed zero.
    fn matches_block(&self, block: Option<&ShaderProperties>) -> bool {
        match (self.source.as_ref(), block) {
            (Some(held), Some(current)) => held.same_bits(current),
            (None, None) => true,
            _ => false,
        }
    }
}

#[derive(Default)]
pub(in crate::offscreen) struct MeshDrawMemory {
    passes: FxHashMap<MeshDraw, PassSets>,
    /// The last mapping of each mesh draw, by the number of the draw in its update.
    drawn: Vec<Option<Drawn>>,
    pub(super) lists: Vec<Option<RetainedMeshList>>,
    empty_block: Arc<PropertyLayer>,
    empty_slot_blocks: Arc<BTreeMap<usize, PropertyLayer>>,
    empty_draw: Arc<PropertyLayer>,
    /// The per-draw layer every batch draw shares, and the light answer it was made for.
    batch_draw: Option<(bool, Arc<PropertyLayer>)>,
}

impl MeshDrawMemory {
    /// The selectors of the passes in `range`, the ones the update before made when they are
    /// the same.
    pub(super) fn indexed(&mut self, draw: MeshDraw, range: Range<usize>, keep: bool) -> Passes {
        if keep
            && let Some(known) = self
                .passes
                .get(&draw)
                .and_then(|sets| sets.indexed.as_ref())
            && known.len() == range.len()
            && known
                .iter()
                .zip(range.clone())
                .all(|(pass, at)| **pass == PassSelector::Index(at))
        {
            return Arc::clone(known);
        }
        let made: Passes = range.map(|at| Arc::new(PassSelector::Index(at))).collect();
        if keep {
            self.sets(draw).indexed = Some(Arc::clone(&made));
        }
        made
    }

    /// The selector of the pass a draw with `tags` runs, shared with the update before.
    pub(super) fn tagged(
        &mut self,
        draw: MeshDraw,
        tags: &[String],
        keep: bool,
        select: impl FnOnce() -> PassSelector,
    ) -> Passes {
        if keep
            && let Some(known) = self
                .passes
                .get(&draw)
                .and_then(|sets| sets.tagged.get(tags))
        {
            return Arc::clone(known);
        }
        let made: Passes = Arc::new([Arc::new(select())]);
        if keep {
            self.sets(draw)
                .tagged
                .insert(tags.to_vec(), Arc::clone(&made));
        }
        made
    }

    fn sets(&mut self, draw: MeshDraw) -> &mut PassSets {
        if self.passes.len() >= REMEMBERED_DRAWS && !self.passes.contains_key(&draw) {
            self.passes.clear();
        }
        self.passes.entry(draw).or_default()
    }

    pub(super) fn empty_slot_blocks(&self) -> Arc<BTreeMap<usize, PropertyLayer>> {
        Arc::clone(&self.empty_slot_blocks)
    }

    pub(super) fn empty_draw(&self) -> Arc<PropertyLayer> {
        Arc::clone(&self.empty_draw)
    }

    /// Only draws issued this update can reuse their lists and layers next time.
    pub(super) fn truncate(&mut self, draw_count: usize) {
        self.lists.truncate(draw_count);
        self.drawn.truncate(draw_count);
    }

    fn take(&mut self, number: usize) -> Option<Drawn> {
        self.drawn.get_mut(number).and_then(Option::take)
    }

    fn put(&mut self, number: usize, drawn: Drawn) {
        if self.drawn.len() <= number {
            self.drawn.resize_with(number + 1, || None);
        }
        self.drawn[number] = Some(drawn);
    }
}

impl Mapper<'_> {
    /// The block and per-draw layers of mesh draw `number` of the update, drawn at `matrix` with
    /// the record's own `block`.
    pub(super) fn counted_layers(
        &mut self,
        number: usize,
        matrix: &[f32; 16],
        block: Option<&ShaderProperties>,
    ) -> (Arc<PropertyLayer>, Arc<PropertyLayer>) {
        let keep = self.storage.cache_drain();
        let lit = self.layerless_light();
        let held = if keep {
            self.storage.mesh_draws.take(number)
        } else {
            None
        };
        let bits = matrix.map(f32::to_bits);
        let mut probe = self.textures.without_notes();
        let mut drawn = match held {
            Some(held)
                if held.matches_block(block)
                    && readings_match(block.into_iter(), &mut probe, &held.readings) =>
            {
                self.textures.apply_notes(&held.notes);
                held
            }
            _ => {
                let mut local = self.textures.without_notes();
                let built = block.map(|block| layer(block, &mut local));
                let held = readings(block.into_iter(), &mut probe);
                let notes = local.into_notes();
                self.textures.apply_notes(&notes);
                Drawn {
                    source: block.cloned(),
                    readings: held,
                    notes,
                    block: built.map_or_else(
                        || Arc::clone(&self.storage.mesh_draws.empty_block),
                        Arc::new,
                    ),
                    placed: None,
                    per_draw: Arc::clone(&self.storage.mesh_draws.empty_draw),
                }
            }
        };
        if drawn.placed != Some((bits, lit)) {
            drawn.per_draw = Arc::new(Self::layerless_draw_lit(matrix, lit));
            drawn.placed = Some((bits, lit));
        }
        let layers = (Arc::clone(&drawn.block), Arc::clone(&drawn.per_draw));
        if keep {
            self.storage.mesh_draws.put(number, drawn);
        }
        layers
    }

    /// The block and per-draw layers of a batch draw. Every batch draw of an update shares the
    /// per-draw layer, which only the frame light changes.
    pub(super) fn batch_layers(&mut self) -> (Arc<PropertyLayer>, Arc<PropertyLayer>) {
        let lit = self.layerless_light();
        let memory = &mut self.storage.mesh_draws;
        let per_draw = match &memory.batch_draw {
            Some((held, per_draw)) if *held == lit => Arc::clone(per_draw),
            _ => {
                let per_draw = Arc::new(Self::layerless_batch_lit(lit));
                memory.batch_draw = Some((lit, Arc::clone(&per_draw)));
                per_draw
            }
        };
        (Arc::clone(&memory.empty_block), per_draw)
    }

    /// Puts mesh draw `renderer` in the frame, unless the frame already holds this very mapping.
    pub(super) fn place_mesh_draw(
        &mut self,
        renderer: worldrunner_render_program::ids::RendererId,
        (mesh, layer): (MeshId, u32),
        (block, per_draw): (Arc<PropertyLayer>, Arc<PropertyLayer>),
        revision: u64,
    ) {
        let materials = Arc::clone(&self.storage.empty_slots);
        let slot_blocks = self.storage.mesh_draws.empty_slot_blocks();
        let held = self.frame.renderers.get(&renderer).is_some_and(|held| {
            held.mesh == mesh
                && held.layer == layer
                && Arc::ptr_eq(&held.materials, &materials)
                && Arc::ptr_eq(&held.block, &block)
                && Arc::ptr_eq(&held.slot_blocks, &slot_blocks)
                && Arc::ptr_eq(&held.per_draw, &per_draw)
        });
        if held {
            self.storage.renderers_written.insert(renderer);
            return;
        }
        self.insert_renderer(
            renderer,
            Renderer {
                revision,
                mesh,
                materials,
                layer,
                block,
                slot_blocks,
                per_draw,
            },
        );
    }
}
