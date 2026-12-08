//! Planning one draw: choosing the program, packing its constants, binding its textures and
//! samplers, and arranging the vertex streams the program reads. Nothing here touches the
//! constants buffers, whose sizes depend on every draw of the frame; a [`DrawPlan`] holds the
//! chunk and offset its constants will have.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::sync::Arc;

use worldrunner_render_post::contracts::ResourceUse;
use worldrunner_render_post::contracts::SamplerBinding;
use worldrunner_render_post::contracts::TextureBinding;

use crate::budget::Reservation;
use crate::error::ProgramError;
use crate::ids::TextureId;
use crate::ids::{MaterialId, ShaderId};
use crate::layers::Layers;
use crate::layout::Slot;
use crate::packet::TargetSignature;
use crate::program::GraphicsProgram;
use crate::runtime::ProgramRuntime;
use crate::sampler::SamplerCache;
use crate::sampler::SamplerState;
use crate::unity::shader::PassSelector;
use crate::unity::shader::ProgramShader;
use crate::unity::shader::Variant;
use crate::unity::state::RenderState;
use crate::unity::state::resolve_state_with;
use crate::unity::targets::BufferTarget;
use crate::unity::targets::ConstantBufferTarget;
use crate::unity::targets::TextureTarget;
use worldrunner_unity_serialized::shader_parameters::ResourceKind;

use super::build_metrics::{BuildMetrics, BuildSpan};
use super::constants_plan::ConstantsPlan;
use super::counts::DrawCounts;
use super::defaults::DeclaredInputs;
use super::defaults::DefaultBuffers;
use super::defaults::declared_inputs;
use super::depth_range;
use super::dots::DotsDraw;
use super::error::OffscreenError;
use super::frame::{Material, UndeclaredTextures};
use super::keywords::{KeywordSetId, KeywordSets, PreparedKeywords};
use super::meshes::MeshTable;
use super::packed_blocks::{GlobalBlocks, GlobalScope, PackedBlocks};
use super::probe::CONSTANT_ENTRY;
use super::probe::CONSTANT_FRAGMENT;
use super::probe::DrawFacts;
use super::sampling;
use super::selection::{
    DrawSource, RetainedDraw, RetainedPlanning, Selection, SelectionKey, mesh_revision,
};
use super::selection_inputs::{InputStamp, SelectionInputs};
use super::steps::Globals;
use super::storage_buffers::PendingStorage;
use super::storage_buffers::check_stage_limits;
use super::storage_buffers::require_buffers;
use super::texel_size;
use super::textures::TextureTable;
use super::tracker::Tracker;
use super::vertices::{GeometryDescription, PlannedGeometry};

/// A graphics program with the parts of its parameters every draw of it needs.
pub(super) struct ProgramEntry {
    pub(super) program: GraphicsProgram,
    pub(super) variant: Arc<Variant>,
    /// The pass of the first sub-shader the program is.
    pub(super) pass: usize,
    pub(super) constants: Vec<ConstantBufferTarget>,
    pub(super) textures: Vec<TextureTarget>,
    /// The structured buffers the stages declare, by the property that names each.
    pub(super) buffers: Vec<BufferTarget>,
    /// The sampler binding split from the texture at a set and binding.
    pub(super) samplers: HashMap<(u32, u32), u32>,
    /// The names the shader gives its samplers, by set and binding.
    pub(super) sampler_names: HashMap<(u32, u32), String>,
    /// The vertex inputs the vertex stage declares, by location.
    pub(super) inputs: DeclaredInputs,
    /// The color locations the fragment stage writes.
    pub(super) color_outputs: Vec<u32>,
}

impl ProgramEntry {
    /// How many vertex inputs the vertex stage declares.
    pub(super) fn vertex_input_count(&self) -> usize {
        self.inputs.count()
    }

    /// The property that names the structured buffer `slot` binds, if a parameter does.
    pub(super) fn buffer_name(&self, slot: &Slot) -> Result<Option<&str>, OffscreenError> {
        let found = self
            .buffers
            .iter()
            .find(|t| (t.set, t.binding) == (slot.set, slot.binding));
        Ok(found.map(|t| t.name.resolve(&[])).transpose()?)
    }
}

/// A constant buffer binding whose bytes are in the constants plan at `offset` of `chunk`.
pub(super) struct PendingConstant {
    pub(super) set: u32,
    pub(super) binding: u32,
    pub(super) visibility: wgpu::ShaderStages,
    pub(super) chunk: usize,
    pub(super) offset: u64,
    pub(super) len: u64,
}

/// Everything a draw needs but the constants buffer.
pub(super) struct DrawPlan {
    pub(super) entry: Arc<ProgramEntry>,
    pub(super) state: RenderState,
    pub(super) constants: Vec<PendingConstant>,
    pub(super) textures: Vec<(u32, TextureBinding)>,
    pub(super) samplers: Vec<(u32, SamplerBinding)>,
    /// The read-only structured buffers the draw binds.
    pub(super) storage: Vec<PendingStorage>,
    pub(super) texture_uses: Vec<ResourceUse>,
    /// What a probed camera render's look needs, noted only while the services are probing.
    pub(super) facts: Option<DrawFacts>,
    /// The texture properties the draw reads a stand-in for, with the reason the layers gave, or
    /// `texture_binding::UNDECLARED_REASON` for a slot no layer explains. A draw left out reports none.
    pub(super) stand_ins: Vec<(String, String)>,
    /// The constant buffer members and state properties no layer supplied. They count as the
    /// frame's only once the draw is kept (see [`Services::keep_unset`]).
    pub(super) unset: BTreeSet<String>,
}

/// Set in the blob number of the key of a program whose fragment stage writes a constant colour,
/// which no shader's blob numbers reach.
const CONSTANT_FRAGMENT_KEY: u32 = 1 << 31;

/// The fragment stage of [`StateVariant::constant_fragment`](super::StateVariant): it reads
/// nothing and binds nothing.
fn constant_fragment() -> Result<crate::module::StageProgram, ProgramError> {
    let module = crate::module::StageModule {
        source: crate::module::StageSource::Wgsl(Arc::from(CONSTANT_FRAGMENT)),
        entry_point: CONSTANT_ENTRY.to_owned(),
        kind: crate::module::StageKind::Fragment,
    };
    Ok(crate::module::StageProgram::new(
        module,
        crate::module::StageDeclarations::default(),
    )?)
}

/// What chooses a draw's program and feeds its parameters.
pub(super) struct DrawSpec<'a> {
    pub(super) shader: ShaderId,
    pub(super) source: DrawSource,
    pub(super) keywords: KeywordSetId,
    pub(super) selector: &'a PassSelector,
    pub(super) layers: Layers<'a>,
    pub(super) global_scope: GlobalScope<'a>,
    /// The instances of a raw buffer the draw makes, when it makes them.
    pub(super) dots: Option<DotsDraw<'a>>,
}

/// The parts of the state a draw is planned from, borrowed from it together.
pub(super) struct Services<'a> {
    pub(super) metrics: Option<&'a BuildMetrics>,
    pub(super) runtime: &'a mut ProgramRuntime,
    pub(super) shaders: &'a mut HashMap<ShaderId, ProgramShader>,
    pub(super) programs: &'a mut HashMap<(ShaderId, usize, u32), Arc<ProgramEntry>>,
    pub(super) samplers: &'a mut SamplerCache,
    /// The program a blit without a material draws with, made on first use.
    pub(super) resample: &'a mut Option<GraphicsProgram>,
    pub(super) textures: &'a TextureTable,
    pub(super) meshes: &'a MeshTable,
    /// The frame's textures for a slot no layer sets and the shader does not declare.
    pub(super) undeclared_textures: UndeclaredTextures,
    pub(super) defaults: DefaultBuffers,
    pub(super) tracker: &'a mut Tracker,
    pub(super) constants: &'a mut ConstantsPlan,
    pub(super) planning: &'a mut RetainedPlanning,
    pub(super) selection_inputs: &'a mut SelectionInputs,
    pub(super) global_blocks: GlobalBlocks,
    pub(super) keyword_sets: &'a mut KeywordSets,
    pub(super) prepared_keywords: PreparedKeywords,
    pub(super) missing: &'a mut BTreeSet<String>,
    pub(super) counts: &'a mut DrawCounts,
    /// The reservations of the storage the frame uses, which the frame holds.
    pub(super) shares: &'a mut Vec<Arc<Reservation>>,
    /// Whether the draws planned now are noted for a camera render's probe.
    pub(super) probing: bool,
    /// Whether the draws planned now use a fragment stage that writes a constant colour, whatever
    /// the pass's own does.
    pub(super) constant_fragment: bool,
}

impl Services<'_> {
    pub(super) fn keywords(
        &mut self,
        material: (MaterialId, &Material),
        globals: Globals<'_>,
        instanced: bool,
    ) -> KeywordSetId {
        self.prepared_keywords.get(
            self.keyword_sets,
            material,
            globals.keywords,
            instanced,
            self.metrics,
        )
    }

    pub(super) fn plan_program(
        &mut self,
        spec: &DrawSpec<'_>,
    ) -> Result<(DrawPlan, PlannedGeometry), OffscreenError> {
        let mut retained = self.planning.take_draw();
        let planned = self.plan_draw(spec, &mut retained);
        self.planning.finish_draw(retained);
        planned
    }

    fn plan_draw(
        &mut self,
        spec: &DrawSpec<'_>,
        retained: &mut RetainedDraw,
    ) -> Result<(DrawPlan, PlannedGeometry), OffscreenError> {
        let inputs = self.selection_inputs.stamp(
            spec.layers.as_slice(),
            matches!(spec.source, DrawSource::Blit(..)),
            spec.dots.map(DotsDraw::size_class),
            self.textures,
        );
        let selected = match &mut retained.selection {
            Some(held) if held.matches(self, spec, inputs) => {
                self.runtime.counters.plans_reused();
                held.key.inputs = inputs;
                held
            }
            selection => {
                self.runtime.counters.plans_selected();
                selection.insert(self.select(spec, inputs)?)
            }
        };
        let plan = self.apply(spec, selected, &mut retained.blocks)?;
        if !std::mem::replace(&mut selected.reads_described, true) {
            self.runtime.counters.reads_described(1);
            if let Some(metrics) = self.metrics {
                metrics
                    .descriptions_rebuilt
                    .set(metrics.descriptions_rebuilt.get() + 1);
            }
        } else if let Some(metrics) = self.metrics {
            metrics
                .descriptions_reused
                .set(metrics.descriptions_reused.get() + 1);
        }
        // Preserve refusal order: mesh channels are checked after bindings.
        let geometry = match &mut selected.geometry {
            Some(geometry) => {
                if let Some(metrics) = self.metrics {
                    metrics
                        .descriptions_reused
                        .set(metrics.descriptions_reused.get() + 1);
                }
                geometry
            }
            empty => {
                let described = GeometryDescription::describe(self, spec.source, &selected.entry)?;
                self.runtime.counters.geometry_described(1);
                if let Some(metrics) = self.metrics {
                    metrics
                        .descriptions_rebuilt
                        .set(metrics.descriptions_rebuilt.get() + 1);
                }
                empty.insert(described)
            }
        };
        Ok((plan, geometry.register(self)?))
    }

    /// Adds the names a kept draw left unset to those the frame reports. A draw left out reports
    /// none, whichever step refused it.
    pub(super) fn keep_unset(&mut self, plan: &DrawPlan) {
        self.missing.extend(plan.unset.iter().cloned());
    }

    /// Build the frame-local bindings and check them against the current tracker.
    fn apply(
        &mut self,
        spec: &DrawSpec<'_>,
        chosen: &mut Selection,
        blocks: &mut PackedBlocks,
    ) -> Result<DrawPlan, OffscreenError> {
        let entry = &chosen.entry;
        let slots = entry.program.layout().slots();
        let mut plan = DrawPlan {
            entry: entry.clone(),
            state: chosen.state.clone(),
            constants: Vec::new(),
            textures: Vec::new(),
            samplers: Vec::new(),
            storage: Vec::new(),
            texture_uses: Vec::new(),
            facts: self.probing.then(DrawFacts::default),
            stand_ins: Vec::new(),
            unset: chosen.unset.clone(),
        };
        let mut textures = chosen.textures.iter_mut().peekable();
        let mut sampler_states = HashMap::new();
        let mut any_unfiltered = false;
        for (index, slot) in slots.iter().enumerate() {
            match slot.ty {
                wgpu::BindingType::Buffer { .. } => {
                    self.bind_constants(spec, entry, slot, &mut plan, blocks)?;
                }
                wgpu::BindingType::Texture { .. } => {
                    let texture = textures.next_if(|texture| texture.slot == index).ok_or(
                        OffscreenError::UnsupportedBinding {
                            set: slot.set,
                            binding: slot.binding,
                            what: "a texture no parameter names",
                        },
                    )?;
                    let read = self.bind_texture(spec, entry, slot, &mut plan, texture)?;
                    any_unfiltered |= read.unfiltered;
                    if let Some(sampler) = entry.samplers.get(&(slot.set, slot.binding)) {
                        let key = (slot.set, *sampler);
                        sampler_states.insert(key, sampling::merge(sampler_states.get(&key), read));
                    }
                }
                _ => {}
            }
        }
        for slot in slots {
            if let wgpu::BindingType::Sampler(kind) = slot.ty {
                let states = (&sampler_states, any_unfiltered);
                self.bind_sampler(entry, slot, kind, states, &mut plan);
            }
        }
        for input in &mut chosen.storage {
            self.bind_storage(spec, input, &mut plan)?;
        }
        Ok(plan)
    }

    /// Select the program and describe its inputs without touching the frame tracker.
    fn select(
        &mut self,
        spec: &DrawSpec<'_>,
        stamp: InputStamp,
    ) -> Result<Selection, OffscreenError> {
        let started = std::time::Instant::now();
        let shader = self
            .shaders
            .get_mut(&spec.shader)
            .ok_or(OffscreenError::UnknownShader(spec.shader))?;
        let resolved = shader.resolve(spec.selector, &self.keyword_sets.names(spec.keywords))?;
        let blob = if self.constant_fragment {
            resolved.blob | CONSTANT_FRAGMENT_KEY
        } else {
            resolved.blob
        };
        let key = (spec.shader, resolved.pass, blob);
        let entry = if let Some(entry) = self.programs.get(&key) {
            entry.clone()
        } else {
            let entry = Arc::new(self.runtime_program(&resolved.variant, resolved.pass)?);
            self.programs.insert(key, entry.clone());
            self.counts.programs_built += 1;
            entry
        };
        self.counts.program_time += started.elapsed();
        let mut state_reads = Vec::new();
        let mut state = resolve_state_with(&resolved.state, |name| {
            let value = spec.layers.value(name);
            state_reads.push((name.to_owned(), value.cloned()));
            value
        })?;
        state.state.depth_compare = depth_range::depth_test(state.state.depth_compare);
        // Refuse procedural vertex inputs before either resource preflight.
        let inputs = entry.vertex_input_count();
        if matches!(spec.source, DrawSource::Generated(..)) && inputs > 0 {
            return Err(OffscreenError::ProceduralVertexInputs {
                shader: spec.shader,
                pass: entry.pass,
                inputs,
            });
        }
        let textures = self.select_textures(spec, &entry)?;
        let storage = require_buffers(spec, &entry, entry.program.layout().slots(), self.defaults)?;
        Ok(Selection {
            entry,
            state: state.state,
            unset: state.defaulted.into_iter().collect(),
            textures,
            storage,
            geometry: None,
            reads_described: false,
            key: SelectionKey {
                program: key,
                constant_fragment: self.constant_fragment,
                source: spec.source,
                mesh: mesh_revision(self, spec.source),
                selector: spec.selector.clone(),
                keywords: spec.keywords,
                inputs: stamp,
                state_reads,
            },
        })
    }

    fn runtime_program(
        &self,
        variant: &Arc<Variant>,
        pass: usize,
    ) -> Result<ProgramEntry, OffscreenError> {
        // The device's limit is checked before the program is made, so a refusal names the buffer.
        let vertex_buffers = variant.vertex.buffer_targets()?;
        let fragment_buffers = variant.fragment.buffer_targets()?;
        check_stage_limits(
            self.runtime
                .device()
                .limits()
                .max_storage_buffers_per_shader_stage,
            [("vertex", &vertex_buffers), ("fragment", &fragment_buffers)],
        )?;
        let stage = |stage: &crate::unity::module::StageProgram| {
            stage.neutral().map_err(ProgramError::from)
        };
        let fragment = if self.constant_fragment {
            constant_fragment()?
        } else {
            stage(&variant.fragment)?
        };
        let color_outputs = fragment.color_outputs();
        let program = self
            .runtime
            .graphics_program(&stage(&variant.vertex)?, &fragment)?;
        let mut constants = variant.vertex.constant_buffer_targets()?;
        constants.extend(variant.fragment.constant_buffer_targets()?);
        let mut textures = variant.vertex.texture_targets()?;
        textures.extend(variant.fragment.texture_targets()?);
        let samplers = sampler_pairs(variant);
        let sampler_names = sampler_names(variant);
        Ok(ProgramEntry {
            program,
            variant: variant.clone(),
            pass,
            constants,
            textures,
            buffers: [vertex_buffers, fragment_buffers].concat(),
            samplers,
            sampler_names,
            inputs: declared_inputs(&variant.vertex),
            color_outputs,
        })
    }

    fn bind_constants(
        &mut self,
        spec: &DrawSpec<'_>,
        entry: &Arc<ProgramEntry>,
        slot: &Slot,
        plan: &mut DrawPlan,
        blocks: &mut PackedBlocks,
    ) -> Result<(), OffscreenError> {
        // A storage buffer is not packed from the layers' values: `require_buffers` found its
        // buffer, and `bind_storage` binds it.
        let wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            ..
        } = slot.ty
        else {
            return Ok(());
        };
        let index = entry
            .constants
            .iter()
            .position(|t| (t.set, t.binding) == (slot.set, slot.binding))
            .ok_or(OffscreenError::UnsupportedBinding {
                set: slot.set,
                binding: slot.binding,
                what: "a uniform buffer no parameter describes",
            })?;
        let _pack_span = BuildSpan::start(self.metrics.map(|metrics| &metrics.pack_constants));
        let target = &entry.constants[index];
        let min_len = usize::try_from(slot.min_size).unwrap_or(usize::MAX);
        let texel_sizes = texel_size::texel_sizes(
            self.textures,
            self.undeclared_textures,
            &spec.layers,
            &target.buffer,
        );
        let mut values = spec.layers.values();
        values.push(&texel_sizes);
        let dots = spec
            .dots
            .map(|dots| dots.values(&target.buffer, &values))
            .transpose()?;
        // The batch's own values come first: they are what the draw's variant is for.
        if let Some(set) = &dots {
            values.insert(0, set);
        }
        let counters = &self.runtime.counters;
        let packed = match self.global_blocks.get(
            spec.global_scope,
            blocks,
            (entry, index, min_len),
            &values,
            counters,
            self.metrics,
        )? {
            Some(shared) => shared,
            None => {
                &blocks
                    .get((entry, index, min_len), &values, counters, self.metrics)?
                    .packed
            }
        };
        if let Some(facts) = plan.facts.as_mut() {
            facts.note_constants(&target.buffer, packed, slot.visibility, &values);
        }
        plan.unset.extend(packed.missing.iter().cloned());
        let placed = self.constants.push(&packed.bytes)?;
        plan.constants.push(PendingConstant {
            set: slot.set,
            binding: slot.binding,
            visibility: slot.visibility,
            chunk: placed.chunk,
            offset: placed.offset,
            len: packed.bytes.len() as u64,
        });
        Ok(())
    }

    /// Imports a texture of the frame and returns it with its own sampler state.
    pub(super) fn import(
        &mut self,
        id: TextureId,
    ) -> Result<(super::tracker::Imported, Option<SamplerState>), OffscreenError> {
        let info = self.textures.get(id)?;
        // A render volume is deep and only kernels touch it. An uploaded 3D source of any depth is
        // a single cell, which a draw samples through a 3D view.
        if info.dimension.is_volume() && info.spec.is_some() {
            return Err(OffscreenError::VolumeInGraph(id));
        }
        if let Some(imported) = self.tracker.imported(id) {
            return Ok((imported, info.sampler));
        }
        for handle in info.handles() {
            self.shares
                .push(self.runtime.store.texture_reservation(handle)?);
        }
        let color = info
            .color
            .map(|handle| self.runtime.gpu_texture(handle))
            .transpose()?;
        let depth = info
            .depth
            .map(|handle| self.runtime.gpu_texture(handle))
            .transpose()?;
        let generation = info.spec.as_ref().map_or(0, |spec| spec.generation);
        let imported = self
            .tracker
            .import(id, color.as_ref(), depth.as_ref(), generation)?;
        Ok((imported, info.sampler))
    }

    /// The target signature of a pass over a texture's color and depth.
    pub(super) fn signature(&self, id: TextureId) -> Result<TargetSignature, OffscreenError> {
        let info = self.textures.get(id)?;
        let Some(depth) = info.depth_format else {
            return Ok(TargetSignature::new(&[info.format], None, 1)?);
        };
        if info.color.is_none() {
            return Ok(TargetSignature::depth_attachment(depth, 1)?);
        }
        Ok(TargetSignature::attachments(
            &[info.format],
            Some(depth),
            1,
        )?)
    }
}

/// The names the variant's stages give their samplers, by set and binding.
fn sampler_names(variant: &Variant) -> HashMap<(u32, u32), String> {
    [&variant.vertex, &variant.fragment]
        .into_iter()
        .flat_map(|stage| stage.resources().iter())
        .filter(|resource| {
            matches!(resource.ty, wgpu::BindingType::Sampler(_)) && !resource.name.is_empty()
        })
        .map(|resource| ((resource.set, resource.binding), resource.name.clone()))
        .collect()
}

/// The prepared sampler binding each prepared texture binding is read with: the binding the
/// preparation split from a combined sampler, or the separate sampler the texture's parameter
/// names.
fn sampler_pairs(variant: &Variant) -> HashMap<(u32, u32), u32> {
    let tables = [&variant.vertex, &variant.fragment].map(|stage| &stage.module().bindings);
    let prepared = |set: u32, unity: u32| {
        tables
            .iter()
            .flat_map(|table| table.iter())
            .find(|b| b.set == set && b.unity_binding == unity)
    };
    let mut pairs: HashMap<(u32, u32), u32> = tables
        .iter()
        .flat_map(|table| table.iter())
        .filter_map(|b| b.sampler_binding.map(|s| ((b.set, b.binding), s)))
        .collect();
    for parameter in &variant.parameters.bindings {
        let ResourceKind::Texture {
            sampler: Some(sampler),
            ..
        } = parameter.kind
        else {
            continue;
        };
        let texture = prepared(
            u32::from(parameter.slot.set),
            u32::from(parameter.slot.binding),
        );
        let sampler = prepared(u32::from(sampler.set), u32::from(sampler.binding));
        if let (Some(texture), Some(sampler)) = (texture, sampler) {
            pairs
                .entry((texture.set, texture.binding))
                .or_insert(sampler.binding);
        }
    }
    pairs
}
