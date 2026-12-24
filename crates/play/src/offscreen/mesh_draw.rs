//! Mesh draws of a command buffer.
//!
//! A `DrawMesh` record draws one sub-mesh of a stored mesh with a matrix and a material's passes
//! into the targets bound at its place in the frame, with the view the script set up last. The
//! host draws it as a renderer list does one renderer: the record makes a renderer of the mesh
//! that carries the record's matrix as its per-object values and the record's property block as
//! its block (between the per-object values and the material), no material slots, and one
//! [`DrawList`] whose items draw the sub-mesh as the record's material, one item for each pass.
//! The mesh, its channels, the material's constants and textures and the render state of the pass
//! are then the ones a list draw gives them. The record's instance count goes to each item.

use rustc_hash::FxHashMap;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use worldrunner_render_program::ids::MaterialId;
use worldrunner_render_program::layers::PropertyLayer;
use worldrunner_render_program::runtime::BufferHandle;
use worldrunner_render_program::unity::offscreen::frame::{
    Attachments, DotsBatch, DrawList, DrawRaster, IndirectArgs, Instances, ListDraw, Record,
};
use worldrunner_world_simulation::graphics::{
    ComputeBufferId, DrawBatch, MaterialId as WorldMaterialId, OffscreenWork, ShaderProperties,
};

use super::frame::{Mapper, Skip};
use super::ids;
use super::lists::{IMAGE_FRONT_FACE, list_pass_selector};
use super::mesh_draw_memory::Passes;
use super::record_set::RecordSet;

/// What a mesh draw makes instances of.
enum Instanced<'a> {
    /// The sub-mesh repeated `instances` times with `matrix` and the record's own `block`.
    Count {
        matrix: &'a [f32; 16],
        block: Option<&'a ShaderProperties>,
        instances: u32,
    },
    /// The sub-mesh repeated as many times as the draw args at byte `offset` of compute buffer
    /// `args` say, with `matrix` and the record's own `block`.
    Indirect {
        matrix: &'a [f32; 16],
        block: Option<&'a ShaderProperties>,
        args: ComputeBufferId,
        offset: u64,
    },
    /// The instances a shader reads from a window of a compute buffer.
    Batch(&'a DrawBatch),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct MeshDraw {
    pub(super) mesh: u64,
    pub(super) submesh: u32,
    pub(super) material: WorldMaterialId,
    pub(super) pass: i32,
}

#[derive(Default)]
pub(super) struct MeshPlans {
    note_scratch: String,
    draws: FxHashMap<MeshDraw, PassPlans>,
}

#[derive(Default)]
struct PassPlans {
    indexed: Option<Result<MeshPlan, Skip>>,
    tagged: HashMap<Vec<String>, Result<MeshPlan, Skip>>,
}

#[derive(Clone)]
struct MeshPlan {
    material: MaterialId,
    passes: Passes,
}

impl PassPlans {
    fn get(&self, tags: &[String]) -> Option<&Result<MeshPlan, Skip>> {
        if tags.is_empty() {
            self.indexed.as_ref()
        } else {
            self.tagged.get(tags)
        }
    }

    fn insert(&mut self, tags: &[String], result: Result<MeshPlan, Skip>) {
        if tags.is_empty() {
            self.indexed = Some(result);
        } else {
            self.tagged.insert(tags.to_vec(), result);
        }
    }
}

/// The renderer a mesh draw makes, and the instances each of its passes draws.
struct Prepared<'a> {
    block: Arc<PropertyLayer>,
    per_draw: Arc<PropertyLayer>,
    instances: PreparedInstances<'a>,
}

enum PreparedInstances<'a> {
    Draw(Instances),
    Batch(BatchInput<'a>),
}

struct BatchInput<'a> {
    identity: BatchIdentity,
    metadata: &'a Arc<[(String, u32)]>,
    visible: &'a [u32],
    window: Range<u64>,
}

impl Prepared<'_> {
    fn owned_instances(&self) -> Instances {
        match &self.instances {
            PreparedInstances::Draw(instances) => instances.clone(),
            PreparedInstances::Batch(batch) => Instances::Dots(DotsBatch {
                buffer: batch.identity.runtime_buffer,
                window: batch.window.clone(),
                metadata: Arc::clone(batch.metadata),
                visible: batch.visible.to_vec(),
            }),
        }
    }
}

struct MeshDrawContext<'a> {
    draw: MeshDraw,
    tags: &'a [String],
    plan: MeshPlan,
    prepared: Prepared<'a>,
    raster: DrawRaster,
    values: Arc<PropertyLayer>,
    number: u64,
    matrix: [u32; 16],
    layer: u32,
}

struct MeshDrawListInputs {
    draw: MeshDraw,
    tags: Vec<String>,
    passes: Passes,
    matrix: [u32; 16],
    block: Arc<PropertyLayer>,
    /// The per-draw layer, which also carries the frame's light answer. The memory that makes it
    /// keeps one `Arc` while its matrix and light answer hold, so a new `Arc` means new values.
    per_draw: Arc<PropertyLayer>,
    /// The batch the draw was made from, or none for a counted or indirect draw. A batch draw
    /// reuses the `Instances` this input holds, so the batch itself need not be kept.
    batch: Option<BatchIdentity>,
    instances: Instances,
    layer: u32,
}

/// The parts of a batch draw the retained compare needs, without the vectors it
/// clones to hold: the buffer, window, metadata and visible indexes are all
/// already held by the draw's `Instances`.
#[derive(Clone, PartialEq, Eq)]
struct BatchIdentity {
    runtime_buffer: BufferHandle,
    buffer: ComputeBufferId,
    offset: u64,
    size: u64,
    layer: u32,
    list: u64,
    split_visibility_mask: u32,
    flags: u32,
}

impl BatchIdentity {
    fn of(batch: &DrawBatch, runtime_buffer: BufferHandle) -> Self {
        Self {
            runtime_buffer,
            buffer: batch.buffer,
            offset: batch.offset,
            size: batch.size,
            layer: batch.layer,
            list: batch.list,
            split_visibility_mask: batch.split_visibility_mask,
            flags: batch.flags,
        }
    }
}

struct MeshDrawListInputRef<'a> {
    draw: MeshDraw,
    tags: &'a [String],
    passes: &'a Passes,
    matrix: [u32; 16],
    block: &'a Arc<PropertyLayer>,
    per_draw: &'a Arc<PropertyLayer>,
    batch: Option<&'a BatchInput<'a>>,
    instances: Option<&'a Instances>,
    layer: u32,
}

impl MeshDrawListInputRef<'_> {
    fn to_owned(&self, prepared: &Prepared<'_>, passes: Passes) -> MeshDrawListInputs {
        MeshDrawListInputs {
            draw: self.draw,
            tags: self.tags.to_vec(),
            passes,
            matrix: self.matrix,
            block: Arc::clone(self.block),
            per_draw: Arc::clone(self.per_draw),
            batch: self.batch.as_ref().map(|batch| batch.identity.clone()),
            instances: prepared.owned_instances(),
            layer: self.layer,
        }
    }
}

pub(super) struct RetainedMeshList {
    inputs: MeshDrawListInputs,
    pub(super) list: Arc<DrawList>,
    pub(super) revision: u64,
}

impl MeshDrawListInputs {
    fn matches(
        &self,
        now: &MeshDrawListInputRef<'_>,
        list: &DrawList,
        target: &Attachments,
        raster: DrawRaster,
        values: &Arc<PropertyLayer>,
    ) -> bool {
        self.draw == now.draw
            && self.tags == now.tags
            && Arc::ptr_eq(&self.passes, now.passes)
            && self.matrix == now.matrix
            && (Arc::ptr_eq(&self.block, now.block) || self.block.same_bits(now.block))
            && (Arc::ptr_eq(&self.per_draw, now.per_draw) || self.per_draw.same_bits(now.per_draw))
            && match (&self.batch, &now.batch) {
                (None, None) => Some(&self.instances) == now.instances,
                (Some(held), Some(now)) => {
                    held == &now.identity
                        && matches!(
                            &self.instances,
                            Instances::Dots(dots)
                                if dots.buffer == now.identity.runtime_buffer
                                    && dots.window == now.window
                                    && dots.metadata == *now.metadata
                                    && dots.visible.as_slice() == now.visible
                        )
                }
                _ => false,
            }
            && self.layer == now.layer
            && list.target == *target
            && list.raster == raster
            && (Arc::ptr_eq(&list.values, values) || list.values.same_bits(values))
    }
}

/// Matrix bits and layer used to compare this draw with the previous frame.
fn mesh_draw_details(instanced: &Instanced<'_>) -> ([u32; 16], u32) {
    match instanced {
        Instanced::Count { matrix, .. } | Instanced::Indirect { matrix, .. } => {
            (matrix.map(f32::to_bits), 0)
        }
        Instanced::Batch(batch) => ([0; 16], batch.layer),
    }
}

fn retained_mesh_draw(
    lists: &[Option<RetainedMeshList>],
    index: usize,
    inputs: &MeshDrawListInputRef<'_>,
    target: &Attachments,
    raster: DrawRaster,
    values: &Arc<PropertyLayer>,
) -> Option<(Arc<DrawList>, u64)> {
    lists
        .get(index)
        .and_then(Option::as_ref)
        .filter(|held| {
            held.inputs
                .matches(inputs, &held.list, target, raster, values)
        })
        .map(|held| (Arc::clone(&held.list), held.revision))
}

fn indexed_range(pass: i32, passes: usize) -> Result<Range<usize>, Skip> {
    match usize::try_from(pass) {
        Ok(one) if one < passes => Ok(one..one + 1),
        Err(_) if passes > 0 => Ok(0..passes),
        _ => Err(Skip::NoSuchPass),
    }
}

impl Mapper<'_> {
    /// The record of mesh `mesh`, its sub-mesh `submesh` drawn with `matrix`, `material` and the
    /// record's own property `block`; `pass` picks the one pass drawn, or every pass in order when
    /// it is -1. Every drawn pass makes `instances` instances of the sub-mesh. A draw of none
    /// checks what any draw does and then makes no record, so the commands around it keep their
    /// order.
    pub(super) fn draw_mesh(
        &mut self,
        draw: MeshDraw,
        matrix: &[f32; 16],
        block: Option<&ShaderProperties>,
        instances: u32,
    ) -> Result<RecordSet, Skip> {
        let counted = Instanced::Count {
            matrix,
            block,
            instances,
        };
        self.mesh_draw(draw, &counted)
    }

    /// The record of `work`, an [`OffscreenWork::DrawMeshIndirect`]; any other work has none.
    pub(super) fn draw_mesh_indirect_work(
        &mut self,
        work: &OffscreenWork,
    ) -> Result<RecordSet, Skip> {
        let OffscreenWork::DrawMeshIndirect {
            mesh,
            matrix,
            material,
            submesh,
            pass,
            block,
            args,
            offset,
        } = work
        else {
            return Ok(RecordSet::None);
        };
        self.draw_mesh_indirect(
            MeshDraw {
                mesh: *mesh,
                submesh: *submesh,
                material: *material,
                pass: *pass,
            },
            matrix,
            block.as_deref(),
            (*args, *offset),
        )
    }

    /// The record of a mesh draw whose instance count is in the draw args at byte `offset` of
    /// compute buffer `args`, which a kernel may write on the device between the draws that read
    /// them. Unlike a counted draw it is never dropped for a count of 0: the count is not known
    /// here. A buffer the host does not hold, or a device that cannot draw with a count a buffer
    /// holds, leaves the draw out.
    pub(super) fn draw_mesh_indirect(
        &mut self,
        draw: MeshDraw,
        matrix: &[f32; 16],
        block: Option<&ShaderProperties>,
        args: (ComputeBufferId, u64),
    ) -> Result<RecordSet, Skip> {
        let indirect = Instanced::Indirect {
            matrix,
            block,
            args: args.0,
            offset: args.1,
        };
        self.mesh_draw(draw, &indirect)
    }

    /// The record of mesh `mesh`, its sub-mesh `submesh` drawn as `material` for each instance
    /// `batch` lists, which the shader reads from the batch's window of its buffer. A buffer the
    /// host does not hold leaves the draw out; a batch that lists no instance draws nothing and
    /// makes no record.
    pub(super) fn draw_mesh_batch(
        &mut self,
        mesh: u64,
        submesh: u32,
        material: WorldMaterialId,
        pass: i32,
        batch: &DrawBatch,
    ) -> Result<RecordSet, Skip> {
        let draw = MeshDraw {
            mesh,
            submesh,
            material,
            pass,
        };
        let records = self.mesh_draw(draw, &Instanced::Batch(batch))?;
        if !records.is_empty() {
            self.note_batch(material, batch);
        }
        Ok(records)
    }

    /// Counts a batch draw that made a record by the shader that draws it, the pass tags it asks
    /// for and the properties the game gave it metadata words for, which is what the world's
    /// batch records leave unnamed. Reuse the formatting buffer across draws.
    fn note_batch(&mut self, material: WorldMaterialId, batch: &DrawBatch) {
        let shader = self
            .snapshot
            .materials
            .get(&material)
            .and_then(|held| self.snapshot.shaders.get(&held.shader))
            .map_or("unknown shader", |shader| shader.name.as_str());
        let key = &mut self.mesh_plans.note_scratch;
        key.clear();
        key.push_str("batch draw: ");
        key.push_str(shader);
        key.push_str(" [");
        for (index, tag) in batch.pass_tags.iter().enumerate() {
            if index > 0 {
                key.push('+');
            }
            key.push_str(tag);
        }
        key.push_str("] properties ");
        for (index, (name, _)) in batch.metadata.iter().enumerate() {
            if index > 0 {
                key.push(',');
            }
            key.push_str(name);
        }
        if let Some(held) = self.report.notes.get_mut(key.as_str()) {
            *held += 1;
        } else {
            self.report.note_many(key, 1);
        }
    }

    fn mesh_draw(&mut self, draw: MeshDraw, instanced: &Instanced<'_>) -> Result<RecordSet, Skip> {
        let started = crate::update_timing::Profile::enabled().then(Instant::now);
        let result = self.mesh_draw_inner(draw, instanced);
        if let Some(started) = started {
            self.report.mesh_list_ns += started.elapsed().as_nanos();
            self.report.mesh_list_calls += 1;
        }
        result
    }

    fn mesh_draw_inner(
        &mut self,
        draw: MeshDraw,
        instanced: &Instanced<'_>,
    ) -> Result<RecordSet, Skip> {
        if let Instanced::Batch(batch) = instanced
            && batch.list != 0
            && !self.batch_layer_allowed(batch.list, batch.layer)?
        {
            return Ok(RecordSet::None);
        }
        let raster = self.draw_target()?;
        let tags = match instanced {
            Instanced::Batch(batch) => &batch.pass_tags[..],
            Instanced::Count { .. } | Instanced::Indirect { .. } => &[],
        };
        let plan = self.mesh_plan(draw, tags)?;
        let (values, _) = self.current_view()?;
        let number = self.script.mesh_draws;
        let Some(prepared) = self.prepare(number, instanced)? else {
            return Ok(RecordSet::None);
        };
        self.script.mesh_draws += 1;
        let (matrix, layer) = mesh_draw_details(instanced);
        self.finish_mesh_draw(MeshDrawContext {
            draw,
            tags,
            plan,
            prepared,
            raster,
            values,
            number,
            matrix,
            layer,
        })
    }

    fn finish_mesh_draw(&mut self, context: MeshDrawContext<'_>) -> Result<RecordSet, Skip> {
        let renderer = ids::mesh_draw_renderer(context.number);
        let input_ref = MeshDrawListInputRef {
            draw: context.draw,
            tags: context.tags,
            passes: &context.plan.passes,
            matrix: context.matrix,
            block: &context.prepared.block,
            per_draw: &context.prepared.per_draw,
            batch: match &context.prepared.instances {
                PreparedInstances::Batch(batch) => Some(batch),
                PreparedInstances::Draw(_) => None,
            },
            instances: match &context.prepared.instances {
                PreparedInstances::Draw(instances) => Some(instances),
                PreparedInstances::Batch(_) => None,
            },
            layer: context.layer,
        };
        let index = usize::try_from(context.number).unwrap_or(usize::MAX);
        let target = self.script.target.as_ref().ok_or(Skip::UnboundTarget)?;
        let retained = retained_mesh_draw(
            &self.storage.mesh_draws.lists,
            index,
            &input_ref,
            target,
            context.raster,
            &context.values,
        );
        if let Some((list, revision)) = retained {
            self.place_mesh_draw(
                renderer,
                (ids::mesh(context.draw.mesh), context.layer),
                (
                    Arc::clone(&context.prepared.block),
                    Arc::clone(&context.prepared.per_draw),
                ),
                revision,
            );
            return Ok(RecordSet::One(Record::Draws(list)));
        }
        let inputs = input_ref.to_owned(&context.prepared, Arc::clone(&context.plan.passes));
        let target = target.clone();
        self.build_mesh_draw(context, inputs, renderer, index, target)
    }

    fn build_mesh_draw(
        &mut self,
        context: MeshDrawContext<'_>,
        inputs: MeshDrawListInputs,
        renderer: worldrunner_render_program::ids::RendererId,
        index: usize,
        target: Attachments,
    ) -> Result<RecordSet, Skip> {
        let MeshDrawContext {
            draw,
            plan,
            prepared,
            raster,
            values,
            layer,
            ..
        } = context;
        let revision = self.storage.next_revision();
        self.place_mesh_draw(
            renderer,
            (ids::mesh(draw.mesh), layer),
            (prepared.block, prepared.per_draw),
            revision,
        );
        let no_values = self.storage.mesh_draws.empty_draw();
        let slot = usize::try_from(draw.submesh).unwrap_or(usize::MAX);
        let mut draws = self.storage.draws.pop().unwrap_or_default();
        draws.extend(plan.passes.iter().map(|pass| ListDraw {
            renderer,
            slot,
            material: Some(plan.material),
            pass: Arc::clone(pass),
            instances: inputs.instances.clone(),
            per_draw: Arc::clone(&no_values),
        }));
        let list = Arc::new(DrawList {
            camera_ui: None,
            raster,
            target,
            values,
            front_face: IMAGE_FRONT_FACE,
            draws,
        });
        let cache = &mut self.storage.mesh_draws.lists;
        if cache.len() <= index {
            cache.resize_with(index + 1, || None);
        }
        cache[index] = Some(RetainedMeshList {
            inputs,
            list: Arc::clone(&list),
            revision,
        });
        Ok(RecordSet::One(Record::Draws(list)))
    }

    fn mesh_plan(&mut self, draw: MeshDraw, tags: &[String]) -> Result<MeshPlan, Skip> {
        let cache = self.storage.cache_drain();
        if cache
            && let Some(known) = self
                .mesh_plans
                .draws
                .get(&draw)
                .and_then(|plans| plans.get(tags))
        {
            return known.clone();
        }
        let plan = self.map_mesh_plan(draw, tags);
        if cache {
            self.mesh_plans
                .draws
                .entry(draw)
                .or_default()
                .insert(tags, plan.clone());
        }
        plan
    }

    fn map_mesh_plan(&mut self, draw: MeshDraw, tags: &[String]) -> Result<MeshPlan, Skip> {
        self.check_sub_mesh(draw.mesh, draw.submesh)?;
        let binding = self.material_binding(draw.material, None)?;
        let keep = self.storage.cache_drain();
        let memory = &mut self.storage.mesh_draws;
        let passes = if tags.is_empty() {
            memory.indexed(draw, indexed_range(draw.pass, binding.info.passes)?, keep)
        } else if binding.info.list_tag(tags).is_some() {
            memory.tagged(draw, tags, keep, || list_pass_selector(tags))
        } else {
            return Err(Skip::NoTaggedPass);
        };
        Ok(MeshPlan {
            material: binding.named,
            passes,
        })
    }

    /// The renderer values and instances of a draw, or `None` for a draw of no instance.
    fn prepare<'a>(
        &mut self,
        number: u64,
        instanced: &'a Instanced<'a>,
    ) -> Result<Option<Prepared<'a>>, Skip> {
        match instanced {
            Instanced::Count { instances: 0, .. } => Ok(None),
            Instanced::Count {
                matrix,
                block,
                instances,
            } => {
                let number = usize::try_from(number).unwrap_or(usize::MAX);
                let (block, per_draw) = self.counted_layers(number, matrix, *block);
                Ok(Some(Prepared {
                    block,
                    per_draw,
                    instances: PreparedInstances::Draw(Instances::Count(*instances)),
                }))
            }
            Instanced::Indirect {
                matrix,
                block,
                args,
                offset,
            } => {
                if !self.available.indirect_draws {
                    return Err(Skip::IndirectUnsupported);
                }
                let buffer = *self
                    .available
                    .buffers
                    .get(args)
                    .ok_or(Skip::BufferUnavailable)?;
                let number = usize::try_from(number).unwrap_or(usize::MAX);
                let (block, per_draw) = self.counted_layers(number, matrix, *block);
                Ok(Some(Prepared {
                    block,
                    per_draw,
                    instances: PreparedInstances::Draw(Instances::Indirect(IndirectArgs {
                        buffer,
                        offset: *offset,
                    })),
                }))
            }
            Instanced::Batch(batch) => self.prepare_batch(batch),
        }
    }

    fn prepare_batch<'a>(&mut self, batch: &'a DrawBatch) -> Result<Option<Prepared<'a>>, Skip> {
        let buffer = *self
            .available
            .buffers
            .get(&batch.buffer)
            .ok_or(Skip::BufferUnavailable)?;
        let end = batch
            .offset
            .checked_add(batch.size)
            .ok_or(Skip::BufferUnavailable)?;
        if batch.visible.is_empty() {
            return Ok(None);
        }
        let (block, per_draw) = self.batch_layers();
        Ok(Some(Prepared {
            block,
            per_draw,
            instances: PreparedInstances::Batch(BatchInput {
                identity: BatchIdentity::of(batch, buffer),
                metadata: &batch.metadata,
                visible: &batch.visible,
                window: batch.offset..end,
            }),
        }))
    }

    /// Whether sub-mesh `submesh` of mesh `mesh` has triangles to draw: the host holds the mesh,
    /// the mesh has such a sub-mesh, and the sub-mesh has indices.
    fn check_sub_mesh(&self, mesh: u64, submesh: u32) -> Result<(), Skip> {
        let mesh = ids::asset_mesh_id(mesh).ok_or(Skip::MeshUnavailable)?;
        let counts = self.meshes.submeshes_for_draw(mesh)?;
        match usize::try_from(submesh).ok().and_then(|at| counts.get(at)) {
            None => Err(Skip::NoSuchSubmesh),
            Some(0) => Err(Skip::EmptyMesh),
            Some(_) => Ok(()),
        }
    }
}
