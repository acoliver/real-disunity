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
use worldrunner_render_program::unity::offscreen::frame::{
    DotsBatch, DrawList, IndirectArgs, Instances, ListDraw, Record,
};
use worldrunner_world_simulation::graphics::{
    ComputeBufferId, DrawBatch, MaterialId as WorldMaterialId, OffscreenWork, ShaderProperties,
};

use super::frame::{Mapper, Skip};
use super::ids;
use super::lists::{IMAGE_FRONT_FACE, list_pass_selector};
use super::mesh_draw_memory::Passes;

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
struct Prepared {
    block: Arc<PropertyLayer>,
    per_draw: Arc<PropertyLayer>,
    instances: Instances,
}

/// The indices of the passes a draw of pass index `pass` makes: that one, or each of the
/// shader's `passes` in order for -1.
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
    ) -> Result<Vec<Record>, Skip> {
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
    ) -> Result<Vec<Record>, Skip> {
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
            return Ok(Vec::new());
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
    ) -> Result<Vec<Record>, Skip> {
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
    ) -> Result<Vec<Record>, Skip> {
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
    /// batch records leave unnamed.
    fn note_batch(&mut self, material: WorldMaterialId, batch: &DrawBatch) {
        let shader = self
            .snapshot
            .materials
            .get(&material)
            .and_then(|held| self.snapshot.shaders.get(&held.shader))
            .map_or("unknown shader", |shader| shader.name.as_str());
        let names: Vec<&str> = batch
            .metadata
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        let note = format!(
            "batch draw: {shader} [{}] properties {}",
            batch.pass_tags.join("+"),
            names.join(","),
        );
        self.report.note_many(&note, 1);
    }

    fn mesh_draw(
        &mut self,
        draw: MeshDraw,
        instanced: &Instanced<'_>,
    ) -> Result<Vec<Record>, Skip> {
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
    ) -> Result<Vec<Record>, Skip> {
        if let Instanced::Batch(batch) = instanced
            && batch.list != 0
            && !self.batch_layer_allowed(batch.list, batch.layer)?
        {
            return Ok(Vec::new());
        }
        let (target, raster) = self.draw_target()?;
        let tags = match instanced {
            Instanced::Batch(batch) => batch.pass_tags.as_slice(),
            Instanced::Count { .. } | Instanced::Indirect { .. } => &[],
        };
        let plan = self.mesh_plan(draw, tags)?;
        let (values, _) = self.current_view()?;
        let number = self.script.mesh_draws;
        let Some(prepared) = self.prepare(number, instanced)? else {
            return Ok(Vec::new());
        };
        let renderer = ids::mesh_draw_renderer(number);
        self.script.mesh_draws += 1;
        let layer = match instanced {
            Instanced::Batch(batch) => batch.layer,
            Instanced::Count { .. } | Instanced::Indirect { .. } => 0,
        };
        self.place_mesh_draw(
            renderer,
            (ids::mesh(draw.mesh), layer),
            (prepared.block, prepared.per_draw),
        );
        let no_values = self.storage.mesh_draws.empty_draw();
        let slot = usize::try_from(draw.submesh).unwrap_or(usize::MAX);
        let mut draws = self.storage.draws.pop().unwrap_or_default();
        draws.extend(plan.passes.iter().map(|pass| ListDraw {
            renderer,
            slot,
            material: Some(plan.material),
            pass: Arc::clone(pass),
            instances: prepared.instances.clone(),
            per_draw: Arc::clone(&no_values),
        }));
        Ok(vec![Record::Draws(Arc::new(DrawList {
            camera_ui: None,
            raster,
            target,
            values,
            front_face: IMAGE_FRONT_FACE,
            draws,
        }))])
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
    fn prepare(
        &mut self,
        number: u64,
        instanced: &Instanced<'_>,
    ) -> Result<Option<Prepared>, Skip> {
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
                    instances: Instances::Count(*instances),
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
                    instances: Instances::Indirect(IndirectArgs {
                        buffer,
                        offset: *offset,
                    }),
                }))
            }
            Instanced::Batch(batch) => {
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
                    instances: Instances::Dots(DotsBatch {
                        buffer,
                        window: batch.offset..end,
                        metadata: batch.metadata.clone(),
                        visible: batch.visible.clone(),
                    }),
                }))
            }
        }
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
