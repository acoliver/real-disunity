//! Planning one draw: choosing the program, packing its constants, binding its textures and
//! samplers, and arranging the vertex streams the program reads. Nothing here touches the
//! constants buffers, whose sizes depend on every draw of the frame; a [`DrawPlan`] holds the
//! chunk and offset its constants will have.

use rustc_hash::FxHashMap;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, OnceLock};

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

use super::block_sources::MemberKeys;
use super::build_metrics::BuildMetrics;
use super::constants_plan::{ConstantsMark, ConstantsPlan};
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
use super::list_effects::Journal;
use super::list_replay::{ListBook, ListBuild};
use super::meshes::MeshTable;
use super::packed_blocks::{GlobalBlocks, GlobalScope};
use super::probe::CONSTANT_ENTRY;
use super::probe::CONSTANT_FRAGMENT;
use super::probe::DrawFacts;
use super::selection::{
    DrawSource, RetainedDraw, RetainedPlanning, Selection, SelectionKey, mesh_revision,
};
use super::selection_inputs::{InputStamp, SelectionInputs};
use super::selection_reads::StateRead;
use super::steps::Globals;
use super::storage_buffers::check_stage_limits;
use super::storage_buffers::require_buffers;
use super::textures::TextureTable;
use super::tracker::Tracker;
use super::vertices::{GeometryDescription, PlannedGeometry};

/// A graphics program with the parts of its parameters every draw of it needs.
pub(super) struct ProgramEntry {
    /// The shader, pass and blob the state keeps the program under, which a replaced shader loses.
    pub(super) key: (ShaderId, usize, u32),
    pub(super) program: GraphicsProgram,
    pub(super) variant: Arc<Variant>,
    /// The pass of the first sub-shader the program is.
    pub(super) pass: usize,
    pub(super) constants: Vec<ConstantBufferTarget>,
    pub(super) block_layouts: Vec<BlockLayout>,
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

pub(super) struct BlockLayout {
    pub(super) neutral: Mutex<Option<(usize, Arc<crate::constants::ConstantLayout>)>>,
    pub(super) keys: OnceLock<Arc<MemberKeys>>,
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

    fn check_vertex_inputs(&self, spec: &DrawSpec<'_>) -> Result<(), OffscreenError> {
        let inputs = self.vertex_input_count();
        if matches!(spec.source, DrawSource::Generated(..)) && inputs > 0 {
            return Err(OffscreenError::ProceduralVertexInputs {
                shader: spec.shader,
                pass: self.pass,
                inputs,
            });
        }
        Ok(())
    }

    /// The property that names the sampled texture `slot` binds, if a parameter does.
    pub(super) fn texture_name(&self, slot: &Slot) -> Result<Option<&str>, OffscreenError> {
        let found = self
            .textures
            .iter()
            .find(|t| (t.set, t.binding) == (slot.set, slot.binding));
        Ok(found.map(|t| t.name.resolve(&[])).transpose()?)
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
    pub(super) shaders: &'a mut FxHashMap<ShaderId, ProgramShader>,
    pub(super) programs: &'a mut FxHashMap<(ShaderId, usize, u32), Arc<ProgramEntry>>,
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
    pub(super) prepared_keywords: &'a mut PreparedKeywords,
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
    /// The lists the last build kept, and what this build replays and keeps of them.
    pub(super) list_book: Option<&'a ListBook>,
    pub(super) lists: &'a mut ListBuild,
    /// What the list being kept imports and writes.
    pub(super) journal: Journal,
}

pub(super) type GeometryCache =
    FxHashMap<u64, Vec<(Arc<GeometryDescription>, Arc<PlannedGeometry>)>>;

fn detached_planning() -> OffscreenError {
    OffscreenError::Refused("retained planning is detached".into())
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
    ) -> Result<(DrawIndex, Arc<PlannedGeometry>), OffscreenError> {
        // Detach the borrow so the planner can use its other services with the slot in place.
        let retained = self.planning.take().ok_or_else(detached_planning)?;
        let planned = retained
            .draw_slot(spec)
            .and_then(|slot| self.plan_draw(spec, slot));
        self.planning = Some(retained);
        planned
    }

    pub(super) fn draw_mark(&self) -> (ConstantsMark, DrawMark) {
        (self.constants.mark(), self.draws.mark())
    }

    pub(super) fn rollback_draw(&mut self, (constants, output): (ConstantsMark, DrawMark)) {
        self.constants.rollback(constants);
        self.draws.rollback(output);
    }

    pub(super) fn planning(&mut self) -> Result<&mut RetainedPlanning, OffscreenError> {
        self.planning.as_deref_mut().ok_or_else(detached_planning)
    }

    fn plan_draw(
        &mut self,
        spec: &DrawSpec<'_>,
        retained: &mut RetainedDraw,
    ) -> Result<(DrawIndex, Arc<PlannedGeometry>), OffscreenError> {
        let inputs = self.selection_inputs.stamp(
            spec.layers.as_slice(),
            matches!(spec.source, DrawSource::Blit(..)),
            spec.dots.map(DotsDraw::size_class),
            self.textures,
        )?;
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
                empty.insert(Arc::new(described))
            }
        };
        let geometry = self.register_geometry(geometry)?;
        Ok((self.draws.push_plan(plan), geometry))
    }

    fn register_geometry(
        &mut self,
        description: &Arc<GeometryDescription>,
    ) -> Result<Arc<PlannedGeometry>, OffscreenError> {
        let key = description.cache_key;
        let hit = self.geometry_cache.get(&key).and_then(|candidates| {
            candidates
                .iter()
                .find(|(cached, _)| cached.same_recipe(description))
                .map(|(_, planned)| Arc::clone(planned))
        });
        if let Some(planned) = hit {
            // A list that shares another list's geometry still reads its buffers, so a replay of
            // it must import them even when the list that first registered them is rebuilt.
            description.note_imports(self)?;
            return Ok(planned);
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
            let entry = Arc::new(self.runtime_program(&resolved.variant, (resolved.pass, key))?);
            self.programs.insert(key, entry.clone());
            self.counts.programs_built += 1;
            entry
        };
        self.counts.program_time += started.elapsed();
        let mut state_reads = Vec::new();
        let layers = spec.layers.as_slice();
        let stamped = stamp.state_names() == self.selection_inputs.state_names().len();
        let state_names = self.selection_inputs.state_names();
        let mut state = resolve_state_with(&resolved.state, |name| {
            let (read, value) =
                StateRead::read(name, layers, stamped && state_names.contains(name));
            state_reads.push(read);
            value
        })?;
        state.state.depth_compare = depth_range::depth_test(state.state.depth_compare);
        // Refuse procedural vertex inputs before either resource preflight.
        entry.check_vertex_inputs(spec)?;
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
        (pass, key): (usize, (ShaderId, usize, u32)),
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
            key,
            program,
            variant: variant.clone(),
            pass,
            block_layouts: constants
                .iter()
                .map(|_| BlockLayout {
                    neutral: Mutex::new(None),
                    keys: OnceLock::new(),
                })
                .collect(),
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

    pub(super) fn import(
        &mut self,
        id: TextureId,
    ) -> Result<(super::tracker::Imported, Option<SamplerState>), OffscreenError> {
        let imported = self.import_texture(id)?;
        self.journal.texture(id, &imported.0);
        Ok(imported)
    }

    fn import_texture(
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
    let mut ordinals = FxHashMap::default();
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

fn sampler_names(variant: &Variant) -> FxHashMap<(u32, u32), String> {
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
fn sampler_pairs(variant: &Variant) -> FxHashMap<(u32, u32), u32> {
    let tables = [&variant.vertex, &variant.fragment].map(|stage| &stage.module().bindings);
    let prepared = |set: u32, unity: u32| {
        tables
            .iter()
            .flat_map(|table| table.iter())
            .find(|b| b.set == set && b.unity_binding == unity)
    };
    let mut pairs: FxHashMap<(u32, u32), u32> = tables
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
