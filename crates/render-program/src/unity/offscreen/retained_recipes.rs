//! Camera recipes kept between builds.
//!
//! Planning a camera record decides which sub-meshes its camera sees, in draw order, and which
//! retained selection each of them uses. That decision is a function of the camera, the globals
//! in force, the drawn renderers and their materials, the textures their layers name and the
//! record's target. A recipe keeps the decision with a stamp of those inputs. A later build whose
//! inputs equal the stamp replays the decision into its own tracker, constants plan and draw
//! lists, which belong to its lease and are never kept. The stamp replaces the walk over all
//! renderers and the check of every selection's reads; binding, constants placement and the
//! raster pass are still made for each build.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::ids::{MaterialId, MeshId, RendererId, TextureId};
use crate::layers::PropertyLayer;
use crate::resources::BufferHandle;
use crate::sampler::SamplerState;

use super::frame::{Camera, GlobalState, Material, OffscreenFrame, Record, Renderer};
use super::meshes::MeshTable;
use super::selection::{RecordKey, TextureRevision};
use super::textures::TextureTable;

/// One sub-mesh a camera sees as (material, renderer, slot), and the serial of the selection its
/// draw was planned with, or `None` when the draw had none.
#[derive(Clone, Copy)]
pub(super) struct VisibleDraw {
    pub(super) draw: (MaterialId, RendererId, usize),
    pub(super) selection: Option<u64>,
}

/// The selection a replayed draw may use without checking its layers, and the one the draw
/// planned last used.
#[derive(Default)]
pub(super) struct Replay {
    pub(super) trusted: Option<u64>,
    pub(super) used: Option<u64>,
}

/// What a camera record's planning depends on, borrowed from the build.
pub(super) struct Inputs<'a> {
    pub(super) frame: &'a OffscreenFrame,
    pub(super) record: &'a Record,
    pub(super) camera: &'a Camera,
    pub(super) globals: &'a Arc<GlobalState>,
    pub(super) textures: &'a TextureTable,
    pub(super) meshes: &'a MeshTable,
}

impl Inputs<'_> {
    /// The renderers the camera draws, in the order it draws equal queues.
    fn drawn(&self) -> impl Iterator<Item = (RendererId, &Renderer)> {
        self.camera.renderers.iter().filter_map(|id| {
            let renderer = self.frame.renderers.get(id)?;
            self.camera
                .draws(*id, renderer.layer)
                .then_some((*id, renderer))
        })
    }

    /// Whether a probe or a test render looks at the record's target, which plans it cold.
    pub(super) fn probed(&self, target: TextureId) -> bool {
        let probe = &self.frame.probe;
        probe.targets.contains(&target)
            || probe.test_targets.contains(&target)
            || probe.variants.contains_key(&target)
    }
}

/// A camera record's planned draws and the inputs they were planned from.
pub(super) struct CameraRecipe {
    stamp: CameraStamp,
    pub(super) draws: Vec<VisibleDraw>,
}

struct CameraStamp {
    key: RecordKey,
    camera: Camera,
    globals: Arc<GlobalState>,
    defaults: [Option<(TextureId, Option<TextureRevision>)>; 3],
    renderers: Vec<DrawnRenderer>,
    materials: Vec<(MaterialId, Option<Material>)>,
    textures: Vec<(TextureId, TextureStamp)>,
}

/// A drawn renderer's fields. The materials list is shared, so equal lists are usually the same
/// allocation.
struct DrawnRenderer {
    id: RendererId,
    mesh: MeshId,
    buffer: Option<BufferHandle>,
    layer: u32,
    materials: Arc<Vec<MaterialId>>,
    block: PropertyLayer,
    slot_blocks: BTreeMap<usize, PropertyLayer>,
    per_draw: PropertyLayer,
}

impl DrawnRenderer {
    fn capture(id: RendererId, renderer: &Renderer, meshes: &MeshTable) -> Self {
        Self {
            id,
            mesh: renderer.mesh,
            buffer: mesh_buffer(meshes, renderer.mesh),
            layer: renderer.layer,
            materials: renderer.materials.clone(),
            block: renderer.block.clone(),
            slot_blocks: renderer.slot_blocks.clone(),
            per_draw: renderer.per_draw.clone(),
        }
    }

    fn matches(&self, id: RendererId, renderer: &Renderer, meshes: &MeshTable) -> bool {
        self.id == id
            && self.mesh == renderer.mesh
            && self.layer == renderer.layer
            && (Arc::ptr_eq(&self.materials, &renderer.materials)
                || self.materials == renderer.materials)
            && self.buffer == mesh_buffer(meshes, renderer.mesh)
            && self.per_draw == renderer.per_draw
            && self.block == renderer.block
            && self.slot_blocks == renderer.slot_blocks
    }
}

fn mesh_buffer(meshes: &MeshTable, mesh: MeshId) -> Option<BufferHandle> {
    meshes.get(mesh).ok().map(|info| info.buffer)
}

/// A texture's storage, generation and sampler, which decide what a draw that reads it binds.
#[derive(PartialEq)]
struct TextureStamp {
    revision: Option<TextureRevision>,
    sampler: Option<SamplerState>,
}

impl TextureStamp {
    fn read(textures: &TextureTable, id: TextureId) -> Self {
        Self {
            revision: TextureRevision::read(textures, id),
            sampler: textures.get(id).ok().and_then(|info| info.sampler),
        }
    }
}

fn defaults(
    frame: &OffscreenFrame,
    textures: &TextureTable,
) -> [Option<(TextureId, Option<TextureRevision>)>; 3] {
    let undeclared = frame.undeclared_textures;
    [undeclared.d2, undeclared.cube, undeclared.d3]
        .map(|id| id.map(|id| (id, TextureRevision::read(textures, id))))
}

impl CameraStamp {
    fn matches(&self, inputs: &Inputs<'_>) -> bool {
        self.camera == *inputs.camera
            && (Arc::ptr_eq(&self.globals, inputs.globals) || self.globals == *inputs.globals)
            && self.key == RecordKey::read(inputs.textures, inputs.frame, inputs.record)
            && self.defaults == defaults(inputs.frame, inputs.textures)
            && self.renderers_match(inputs)
            && self
                .materials
                .iter()
                .all(|(id, held)| inputs.frame.materials.get(id) == held.as_ref())
            && self
                .textures
                .iter()
                .all(|(id, held)| TextureStamp::read(inputs.textures, *id) == *held)
    }

    fn renderers_match(&self, inputs: &Inputs<'_>) -> bool {
        let mut held = self.renderers.iter();
        for (id, renderer) in inputs.drawn() {
            match held.next() {
                Some(kept) if kept.matches(id, renderer, inputs.meshes) => {}
                _ => return false,
            }
        }
        held.next().is_none()
    }
}

impl CameraRecipe {
    /// Keeps the draws a cold plan of the record made, with the inputs it made them from.
    pub(super) fn capture(inputs: &Inputs<'_>, draws: Vec<VisibleDraw>) -> Self {
        let renderers: Vec<_> = inputs
            .drawn()
            .map(|(id, renderer)| DrawnRenderer::capture(id, renderer, inputs.meshes))
            .collect();
        let mut seen = BTreeSet::new();
        let materials: Vec<_> = inputs
            .drawn()
            .flat_map(|(_, renderer)| renderer.materials.iter().copied())
            .filter(|id| seen.insert(*id))
            .map(|id| (id, inputs.frame.materials.get(&id).cloned()))
            .collect();
        Self {
            stamp: CameraStamp {
                key: RecordKey::read(inputs.textures, inputs.frame, inputs.record),
                camera: inputs.camera.clone(),
                globals: inputs.globals.clone(),
                defaults: defaults(inputs.frame, inputs.textures),
                textures: read_textures(inputs, &materials),
                renderers,
                materials,
            },
            draws,
        }
    }
}

/// The stamp of every texture a layer the camera's draws read names.
fn read_textures(
    inputs: &Inputs<'_>,
    materials: &[(MaterialId, Option<Material>)],
) -> Vec<(TextureId, TextureStamp)> {
    let mut layers: Vec<&PropertyLayer> = vec![&inputs.camera.values, &inputs.globals.values];
    for (_, renderer) in inputs.drawn() {
        layers.push(&renderer.block);
        layers.push(&renderer.per_draw);
        layers.extend(renderer.slot_blocks.values());
    }
    for material in materials
        .iter()
        .filter_map(|(_, material)| material.as_ref())
    {
        layers.extend([
            &material.properties,
            &material.fallback,
            &material.below_globals,
        ]);
    }
    let ids: BTreeSet<TextureId> = layers
        .iter()
        .flat_map(|layer| layer.textures.values().map(|input| input.texture))
        .collect();
    ids.into_iter()
        .map(|id| (id, TextureStamp::read(inputs.textures, id)))
        .collect()
}

/// The recipes of the last build that kept any, by record index.
#[derive(Default)]
pub(super) struct RecipeBook {
    slots: Vec<Option<CameraRecipe>>,
}

impl RecipeBook {
    /// The recipe of record `index` when every input it was planned from is unchanged.
    pub(super) fn matching(&self, index: usize, inputs: &Inputs<'_>) -> Option<&CameraRecipe> {
        self.slots
            .get(index)?
            .as_ref()
            .filter(|recipe| recipe.stamp.matches(inputs))
    }

    /// Keeps what a build that succeeded replayed and planned. A record that neither replayed
    /// nor made a recipe keeps none.
    pub(super) fn publish(&mut self, fresh: Fresh, records: usize) {
        if !fresh.enabled {
            return;
        }
        let mut next: Vec<Option<CameraRecipe>> = (0..records).map(|_| None).collect();
        for &index in &fresh.replayed {
            next[index] = self.slots.get_mut(index).and_then(Option::take);
        }
        for (index, recipe) in fresh.recipes {
            next[index] = Some(recipe);
        }
        self.slots = next;
    }
}

/// What one build replayed and the recipes it planned.
#[derive(Default)]
pub(super) struct Fresh {
    enabled: bool,
    replayed: Vec<usize>,
    replayed_draws: usize,
    recipes: Vec<(usize, CameraRecipe)>,
}

impl Fresh {
    /// A build that replays and keeps recipes when `enabled`, and plans everything otherwise.
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    /// Notes that record `index` replayed its recipe of `draws` draws.
    pub(super) fn replayed(&mut self, index: usize, draws: usize) {
        self.replayed.push(index);
        self.replayed_draws += draws;
    }

    pub(super) fn planned(&mut self, index: usize, recipe: CameraRecipe) {
        self.recipes.push((index, recipe));
    }

    /// The records, camera passes and draws replayed. A camera record is one pass.
    pub(super) fn replayed_counts(&self) -> (usize, usize) {
        (self.replayed.len(), self.replayed_draws)
    }
}
