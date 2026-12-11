//! Planning one draw: choosing the program, packing its constants, binding its textures and
//! samplers, and arranging the vertex streams the program reads. Nothing here touches the
//! constants buffers, whose sizes depend on every draw of the frame; a [`DrawPlan`] holds the
//! chunk and offset its constants will have.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::sync::Arc;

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
use super::frame_draws::{BindingRanges, DrawIndex, DrawMark, FrameDraws};
use super::keywords::{KeywordSetId, KeywordSets, PreparedKeywords};
use super::meshes::MeshTable;
use super::packed_blocks::{GlobalBlocks, GlobalScope, PackedBlocks};
use super::probe::CONSTANT_ENTRY;
use super::probe::CONSTANT_FRAGMENT;
use super::probe::DrawFacts;
use super::retained_recipes::{Fresh, RecipeBook, Replay};
use super::sampling;
use super::selection::{
    DrawSource, RetainedDraw, RetainedPlanning, Selection, SelectionKey, mesh_revision,
};
use super::selection_inputs::{InputStamp, SelectionInputs};
use super::steps::Globals;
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
    /// Sampler slot index paired with each texture slot.
    pub(super) sampler_indices: Vec<Option<usize>>,
    pub(super) textures: Vec<TextureTarget>,
    /// The structured buffers the stages declare, by the property that names each.
    pub(super) buffers: Vec<BufferTarget>,
    pub(super) sampler_slots: Vec<SamplerSlot>,
    /// The vertex inputs the vertex stage declares, by location.
    pub(super) inputs: DeclaredInputs,
    /// The color locations the fragment stage writes.
    pub(super) color_outputs: Vec<u32>,
    /// Invariant binding actions, compiled once for retained draw plans.
    pub(super) binding_actions: Vec<BindingAction>,
}

#[derive(Clone, Copy)]
pub(super) enum BindingAction {
    Uniform {
        slot: usize,
        constant: Option<usize>,
    },
    Texture {
        slot: usize,
    },
}

pub(super) struct SamplerSlot {
    pub(super) layout: usize,
    pub(super) kind: wgpu::SamplerBindingType,
    pub(super) name: Option<String>,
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
    pub(super) bindings: BindingRanges,
    /// What a probed camera render's look needs, noted only while the services are probing.
    pub(super) facts: Option<Box<DrawFacts>>,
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
    pub(super) draws: &'a mut FrameDraws,
    pub(super) planning: Option<&'a mut RetainedPlanning>,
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
    /// Current-lease geometry payloads shared by equivalent draw recipes.
    pub(super) geometry_cache: GeometryCache,
    /// The camera recipes earlier builds kept, or none when this build plans everything.
    pub(super) recipes: Option<&'a RecipeBook>,
    /// What this build replayed and the recipes it made, which are kept once it succeeds.
    pub(super) fresh: &'a mut Fresh,
    /// The selection a replayed draw trusts, and the one the draw last planned used.
    pub(super) replay: Replay,
}

pub(super) type GeometryCache = HashMap<u64, Vec<(Arc<GeometryDescription>, Arc<PlannedGeometry>)>>;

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
    ) -> Result<(DrawIndex, Arc<PlannedGeometry>), OffscreenError> {
        // Detach the borrow so the planner can use its other services with the slot in place.
        let retained = self.planning.take().expect("retained planning is attached");
        let planned = self.plan_draw(spec, retained.draw_slot(spec));
        self.planning = Some(retained);
        planned
    }

    pub(super) fn draw_mark(&self) -> (usize, DrawMark) {
        (self.constants.mark(), self.draws.mark())
    }

    pub(super) fn rollback_draw(&mut self, (constants, output): (usize, DrawMark)) {
        self.constants.rollback(constants);
        self.draws.rollback(output);
    }

    pub(super) fn planning(&mut self) -> &mut RetainedPlanning {
        self.planning
            .as_deref_mut()
            .expect("retained planning is attached")
    }

    fn plan_draw(
        &mut self,
        spec: &DrawSpec<'_>,
        retained: &mut RetainedDraw,
    ) -> Result<(DrawIndex, Arc<PlannedGeometry>), OffscreenError> {
        let trusted = self.replay.trusted.take();
        let selected = match &mut retained.selection {
            Some(held) if trusted == Some(held.serial) && held.matches_identity(self, spec) => {
                self.runtime.counters.plans_reused();
                held
            }
            selection => self.selected(spec, selection)?,
        };
        self.replay.used = Some(selected.serial);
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
                empty.insert(Arc::new(described))
            }
        };
        let geometry = self.register_geometry(geometry)?;
        Ok((self.draws.push_plan(plan), geometry))
    }

    /// The retained selection when its inputs still match, else a new one.
    fn selected<'s>(
        &mut self,
        spec: &DrawSpec<'_>,
        selection: &'s mut Option<Selection>,
    ) -> Result<&'s mut Selection, OffscreenError> {
        let inputs = self.selection_inputs.stamp(
            spec.layers.as_slice(),
            matches!(spec.source, DrawSource::Blit(..)),
            spec.dots.map(DotsDraw::size_class),
            self.textures,
        );
        if selection
            .as_ref()
            .is_some_and(|held| held.matches(self, spec, inputs))
        {
            self.runtime.counters.plans_reused();
            let held = selection.as_mut().expect("a matching selection");
            held.key.inputs = inputs;
            return Ok(held);
        }
        self.runtime.counters.plans_selected();
        Ok(selection.insert(self.select(spec, inputs)?))
    }

    fn register_geometry(
        &mut self,
        description: &Arc<GeometryDescription>,
    ) -> Result<Arc<PlannedGeometry>, OffscreenError> {
        let key = description.cache_key;
        if let Some((_, planned)) = self.geometry_cache.get(&key).and_then(|candidates| {
            candidates
                .iter()
                .find(|(cached, _)| cached.same_recipe(description))
        }) {
            return Ok(planned.clone());
        }
        #[cfg(feature = "test-support")]
        if let Some(metrics) = self.metrics {
            metrics
                .geometry_registrations
                .set(metrics.geometry_registrations.get() + 1);
        }
        let planned = Arc::new(description.register(self)?);
        self.geometry_cache
            .entry(key)
            .or_default()
            .push((description.clone(), planned.clone()));
        Ok(planned)
    }

    /// Move kept-only diagnostics out of the frame row once the draw passed its checks.
    pub(super) fn note_kept(&mut self, index: DrawIndex) {
        let plan = self.draws.plan_mut(index);
        self.counts.note_stand_ins(&plan.stand_ins);
        plan.stand_ins.clear();
        self.missing.append(&mut plan.unset);
    }

    /// Reuse retained binding descriptions when valid, otherwise build a complete new plan.
    fn apply(
        &mut self,
        spec: &DrawSpec<'_>,
        chosen: &mut Selection,
        blocks: &mut PackedBlocks,
    ) -> Result<DrawPlan, OffscreenError> {
        if let Some(plan) = self.reuse_applied(spec, chosen, blocks)? {
            return Ok(plan);
        }
        self.apply_full(spec, chosen, blocks)
    }

    /// Build the frame-local bindings from scratch and check them against the current tracker.
    fn apply_full(
        &mut self,
        spec: &DrawSpec<'_>,
        chosen: &mut Selection,
        blocks: &mut PackedBlocks,
    ) -> Result<DrawPlan, OffscreenError> {
        #[cfg(feature = "test-support")]
        if let Some(metrics) = self.metrics {
            metrics
                .draw_plans_applied
                .set(metrics.draw_plans_applied.get() + 1);
        }
        chosen.applied = false;
        let entry = &chosen.entry;
        let slots = entry.program.layout().slots();
        let mut plan = DrawPlan {
            entry: entry.clone(),
            state: chosen.state.clone(),
            bindings: BindingRanges::default(),
            facts: self.probing.then(Box::default),
            stand_ins: Vec::new(),
            unset: chosen.unset.clone(),
        };
        let mut textures = chosen.textures.iter_mut().peekable();
        let mark = self.draws.binding_mark();
        self.draws.sampler_states.clear();
        self.draws
            .sampler_states
            .resize(entry.sampler_slots.len(), None);
        let mut any_unfiltered = false;
        for action in &entry.binding_actions {
            match *action {
                BindingAction::Uniform {
                    slot: index,
                    constant,
                } => {
                    let slot = &slots[index];
                    let constant = constant.ok_or(OffscreenError::UnsupportedBinding {
                        set: slot.set,
                        binding: slot.binding,
                        what: "a uniform buffer no parameter describes",
                    })?;
                    self.bind_constants(spec, entry, constant, slot, &mut plan, blocks)?;
                }
                BindingAction::Texture { slot: index } => {
                    let slot = &slots[index];
                    let texture = textures.next_if(|texture| texture.slot == index).ok_or(
                        OffscreenError::UnsupportedBinding {
                            set: slot.set,
                            binding: slot.binding,
                            what: "a texture no parameter names",
                        },
                    )?;
                    let (id, read) = self.bind_texture(spec, entry, slot, &mut plan, texture)?;
                    self.draws.textures.push(id);
                    any_unfiltered |= read.unfiltered;
                    if let Some(sampler) = entry.sampler_indices[index] {
                        let state = &mut self.draws.sampler_states[sampler];
                        #[cfg(feature = "test-support")]
                        if let Some(metrics) = self.metrics {
                            metrics
                                .sampler_states_merged
                                .set(metrics.sampler_states_merged.get() + 1);
                        }
                        *state = Some(sampling::merge(state.as_ref(), read));
                    }
                }
            }
        }
        chosen.sampler_states.clone_from(&self.draws.sampler_states);
        for (index, sampler) in entry.sampler_slots.iter().enumerate() {
            self.bind_sampler(sampler, &slots[sampler.layout], index, any_unfiltered);
        }
        for input in &mut chosen.storage {
            self.bind_storage(spec, input)?;
        }
        plan.bindings = self.draws.ranges(mark);
        chosen.applied = true;
        Ok(plan)
    }

    /// Rebind a retained selection's plan whose invariants still hold: the same program entry
    /// and the same ordered binding actions, with every item re-placed in this build's
    /// frame-local lists and re-checked against this build's tracker. Camera and time uniform
    /// data flows through the blocks' own value check exactly as the full path checks it.
    ///
    /// The retained selection is only read for its invariant binding descriptions. All lists,
    /// tracker registrations and constant placements belong to this build. A refusal invalidates
    /// the retained marker and propagates so the caller can roll back its draw mark.
    ///
    /// # Errors
    /// Propagates a refusal from a rebind after invalidating the retained plan.
    fn reuse_applied(
        &mut self,
        spec: &DrawSpec<'_>,
        chosen: &mut Selection,
        blocks: &mut PackedBlocks,
    ) -> Result<Option<DrawPlan>, OffscreenError> {
        if !std::mem::replace(&mut chosen.applied, false) {
            return Ok(None);
        }
        let entry = chosen.entry.clone();
        let mark = self.draws.binding_mark();
        let mut plan = DrawPlan {
            entry: entry.clone(),
            state: chosen.state.clone(),
            bindings: BindingRanges::default(),
            facts: self.probing.then(Box::default),
            stand_ins: Vec::new(),
            unset: chosen.unset.clone(),
        };
        let result = self.rebind_items(spec, chosen, &entry, &mut plan, blocks);
        match result {
            Ok(()) => {
                chosen.applied = true;
                plan.bindings = self.draws.ranges(mark);
                Ok(Some(plan))
            }
            Err(error) => {
                // One invalid binding clears the retained marker; the caller rolls back
                // every resource registered before the refusal.
                chosen.applied = false;
                Err(error)
            }
        }
    }

    /// Re-place each invariant item of the retained plan into this build's lists.
    fn rebind_items(
        &mut self,
        spec: &DrawSpec<'_>,
        chosen: &mut Selection,
        entry: &Arc<ProgramEntry>,
        plan: &mut DrawPlan,
        blocks: &mut PackedBlocks,
    ) -> Result<(), OffscreenError> {
        let slots = entry.program.layout().slots();
        self.draws.sampler_states.clear();
        self.draws
            .sampler_states
            .resize(entry.sampler_slots.len(), None);
        let mut any_unfiltered = false;
        let mut textures = chosen.textures.iter_mut().peekable();
        for action in &entry.binding_actions {
            match *action {
                BindingAction::Uniform {
                    slot: index,
                    constant,
                } => {
                    let slot = &slots[index];
                    let constant = constant.ok_or(OffscreenError::UnsupportedBinding {
                        set: slot.set,
                        binding: slot.binding,
                        what: "a uniform buffer no parameter describes",
                    })?;
                    self.bind_constants(spec, entry, constant, slot, plan, blocks)?;
                }
                BindingAction::Texture { slot: index } => {
                    let slot = &slots[index];
                    let chosen_texture = textures.next_if(|texture| texture.slot == index).ok_or(
                        OffscreenError::UnsupportedBinding {
                            set: slot.set,
                            binding: slot.binding,
                            what: "a texture no parameter names",
                        },
                    )?;
                    let (id, read) = self.bind_texture(spec, entry, slot, plan, chosen_texture)?;
                    self.draws.textures.push(id);
                    any_unfiltered |= read.unfiltered;
                }
            }
        }
        self.draws.sampler_states.clone_from(&chosen.sampler_states);
        for (index, sampler) in entry.sampler_slots.iter().enumerate() {
            self.bind_sampler(sampler, &slots[sampler.layout], index, any_unfiltered);
        }
        for input in &mut chosen.storage {
            self.bind_storage(spec, input)?;
        }
        Ok(())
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
            sampler_states: Vec::new(),
            textures,
            storage,
            geometry: None,
            reads_described: false,
            applied: false,
            serial: self.selection_inputs.next_serial(),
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
        let slots = program.layout().slots();
        let (sampler_indices, sampler_slots) = compile_samplers(variant, slots);
        let binding_actions = slots
            .iter()
            .enumerate()
            .filter_map(|(slot_index, slot)| match slot.ty {
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    ..
                } => Some(BindingAction::Uniform {
                    slot: slot_index,
                    constant: constants.iter().position(|target| {
                        (target.set, target.binding) == (slot.set, slot.binding)
                    }),
                }),
                wgpu::BindingType::Texture { .. } => {
                    Some(BindingAction::Texture { slot: slot_index })
                }
                _ => None,
            })
            .collect();
        Ok(ProgramEntry {
            program,
            variant: variant.clone(),
            pass,
            constants,
            sampler_indices,
            textures,
            buffers: [vertex_buffers, fragment_buffers].concat(),
            sampler_slots,
            inputs: declared_inputs(&variant.vertex),
            color_outputs,
            binding_actions,
        })
    }

    fn bind_constants(
        &mut self,
        spec: &DrawSpec<'_>,
        entry: &Arc<ProgramEntry>,
        index: usize,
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
        let _pack_span = BuildSpan::start(self.metrics.map(|metrics| &metrics.pack_constants));
        let target = &entry.constants[index];
        let min_len = usize::try_from(slot.min_size).unwrap_or(usize::MAX);
        let texel_sizes = texel_size::texel_sizes(
            self.textures,
            self.undeclared_textures,
            &spec.layers,
            &target.buffer,
        );
        let mut sets = [&texel_sizes; super::steps::MAX_DRAW_LAYERS + 2];
        let layers = spec.layers.as_slice();
        for (set, layer) in sets[1..].iter_mut().zip(layers) {
            *set = &layer.values;
        }
        let end = layers.len() + 2;
        let values = &sets[1..end];
        let dots = spec
            .dots
            .map(|dots| dots.values(&target.buffer, values))
            .transpose()?;
        // The batch's own values come first: they are what the draw's variant is for.
        let values = if let Some(set) = &dots {
            sets[0] = set;
            &sets[..end]
        } else {
            values
        };
        let counters = &self.runtime.counters;
        let block = match self.global_blocks.get(
            spec.global_scope,
            blocks,
            (entry, index, min_len),
            values,
            counters,
            self.metrics,
        )? {
            Some(shared) => shared,
            None => blocks
                .get((entry, index, min_len), values, counters, self.metrics)?
                .clone(),
        };
        let packed = &block.packed;
        if let Some(facts) = plan.facts.as_mut() {
            facts.note_constants(&target.buffer, packed, slot.visibility, values);
        }
        plan.unset.extend(packed.missing.iter().cloned());
        let identity = Some(block.identity());
        let placed = self
            .constants
            .push_identified(&packed.bytes, identity, self.metrics)?;
        self.draws.pending.push(PendingConstant {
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
fn compile_samplers(variant: &Variant, slots: &[Slot]) -> (Vec<Option<usize>>, Vec<SamplerSlot>) {
    let pairs = sampler_pairs(variant);
    let mut names = sampler_names(variant);
    let mut samplers = Vec::new();
    let mut ordinals = HashMap::new();
    for (layout, slot) in slots.iter().enumerate() {
        if let wgpu::BindingType::Sampler(kind) = slot.ty {
            let key = (slot.set, slot.binding);
            ordinals.insert(key, samplers.len());
            samplers.push(SamplerSlot {
                layout,
                kind,
                name: names.remove(&key),
            });
        }
    }
    let indices = slots
        .iter()
        .map(|slot| {
            let binding = pairs.get(&(slot.set, slot.binding))?;
            ordinals.get(&(slot.set, *binding)).copied()
        })
        .collect();
    (indices, samplers)
}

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
