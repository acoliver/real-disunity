//! Game material programs, which the objects draw the levels of a game-declared vertex format
//! with. A game registers one per declared format; until it does, nothing draws those levels.
mod constants;
mod early;
mod error;
mod group_checks;
pub(crate) mod groups;
mod imports;
mod inputs;
mod install;
mod pool;
mod uniform;
mod unpack;
mod validation;
pub use error::{ConstantsFault, GameProgramError};
use imports::{declared_imports_of, resolved_tables};
use parking_lot::RwLock;
use std::collections::BTreeMap;
use std::sync::Arc;
pub(crate) use unpack::DeclaredUnpack;

use worldrunner_render_plan::DeclaredVertexFormat;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::{
    GraphicsProgram, Import, ImportTable, ImportedResource, ImportedTexture, Keepalive,
    PipelineDraw, PreparedPipeline, PreparedSet, ProgramRuntime, VertexLayoutSpec,
};

use crate::object::{GameImportSource, GameMaterialImports};
use worldrunner_render_program::variant::FeatureSet;

use super::PreparedObjects;
use crate::draw::DrawError;
use crate::object::program::{Context, WeakContext};
use crate::object::{GameCullMode, GameMaterialProgram, GameMaterialPrograms};
use crate::terrain::program::RuntimeTarget;

/// A game program with the scene's format it reads, the vertex layout made from that format and
/// the set-1 imports of each scene material it draws.
#[derive(Clone)]
pub(crate) struct DeclaredMaterial {
    program: GameMaterialProgram,
    instance_data: Option<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
    frame_constants: Option<FrameConstants>,
    layout: VertexLayoutSpec,
    tables: BTreeMap<usize, Arc<ImportTable>>,
    zeroed_blocks: Option<uniform::ZeroedBlocks>,
}

#[derive(Clone)]
pub(crate) struct FrameConstants {
    buffer: worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
    blocks: BTreeMap<u32, (u64, u64)>,
    /// What the last submitted write left in each block.
    submitted: Arc<RwLock<BlockBytes>>,
    /// What `update_game_material_inputs` last sent for the registered groups, zeros at first.
    sent: Arc<RwLock<BlockBytes>>,
}

/// The bytes of each frame-constant block, by its declared index.
type BlockBytes = BTreeMap<u32, Arc<[u8]>>;

pub(crate) struct PreparedImportRefresh {
    tables: BTreeMap<(u16, u16), BTreeMap<usize, Arc<ImportTable>>>,
    resolutions: Vec<ResolvedImport>,
}
/// The context, pipeline index, material, declared format and selector of a prepared declared
/// pipeline.
type DeclaredKey = (u64, usize, usize, u16, DeclaredSelector);

/// The program choice of a declared draw and whether it draws both faces. Placements use choice 0
/// with the culling of their program. A mirrored winding is part of the pipeline index instead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DeclaredSelector {
    pub(crate) choice: u16,
    pub(crate) two_sided: bool,
}

impl DeclaredSelector {
    pub(crate) fn of(group: &crate::object::InstanceGroup) -> Self {
        Self {
            choice: group.choice,
            two_sided: group.draw.winding == crate::object::Winding::TwoSided,
        }
    }
}

#[derive(Clone)]
pub(crate) struct PreparedDeclaredPipeline {
    pub(crate) pipeline: Arc<PreparedPipeline>,
    pub(crate) unpack: DeclaredUnpackBinding,
}

#[derive(Clone)]
pub(crate) enum DeclaredUnpackBinding {
    NotRequired,
    Required(wgpu::BindGroup),
}

/// The context, stage content, declared format and program features of a built declared program.
type ProgramKey = (u64, Vec<u8>, u16, u16, FeatureSet);

/// The declared formats of the scene and the programs registered for them.
#[derive(Default)]
pub(crate) struct Declared {
    formats: Vec<DeclaredVertexFormat>,
    materials: BTreeMap<(u16, u16), Arc<DeclaredMaterial>>,
    pipelines:
        parking_lot::RwLock<BTreeMap<DeclaredKey, (WeakContext, Arc<PreparedDeclaredPipeline>)>>,
    /// One program per context, stage content, format and features, shared by equal material variants.
    programs: parking_lot::RwLock<BTreeMap<ProgramKey, (WeakContext, GraphicsProgram)>>,
    /// The contexts whose selectable choices already have their pipelines.
    early: parking_lot::RwLock<early::EarlyContexts>,
    unpack: Option<DeclaredUnpack>,
    /// The resident imports the installed programs resolved, in installation order.
    import_resolutions: Vec<ResolvedImport>,
    /// The resident geometry as of the latest installation.
    group_geometry: groups::GroupGeometry,
    /// The uniform block sizes of the installed vertex-only programs.
    group_blocks: uniform::GroupBlocks,
    block_pool: Arc<pool::BlockPool>,
    selected_constants: RwLock<Option<constants::SelectedConstants>>,
    active: RwLock<Arc<ActiveGroups>>,
    registered: RwLock<Option<Arc<ActiveGroups>>>,
}

#[derive(Default)]
pub(crate) struct ActiveGroups {
    pub(crate) groups: Vec<Arc<groups::PreparedGroup>>,
    pub(crate) sourced: bool,
    pub(crate) owner:
        Option<worldrunner_render_gpu::submission::FrameOwner<Vec<groups::PreparedGroupRecords>>>,
}

impl Drop for ActiveGroups {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            owner.detach();
        }
    }
}

/// One declared import, resolved against the resident scene at installation.
///
/// `identity` includes the import-source kind and its raw handle or block index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedImport {
    pub(crate) format_id: u16,
    pub(crate) material: usize,
    pub(crate) semantic: String,
    pub(crate) identity: (u8, u32),
    pub(crate) uploaded: bool,
}

/// A pipeline index, a material and the declared format of the level drawn with them.
pub(crate) type DeclaredPair = (usize, usize, u16);

/// The offset of a declared level's unpack slot and the value written there.
pub(crate) type UnpackSlot = (u32, [f32; 4]);

impl std::fmt::Debug for Declared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Declared")
            .field("formats", &self.formats.len())
            .field("programs", &self.materials.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Declared {
    /// What the draws of `program` bind at set 3: the unpack values and the instance data of `game`.
    fn unpack_binding(
        &self,
        context: &Context,
        program: &GraphicsProgram,
        game: &DeclaredMaterial,
        key: (u16, u16),
    ) -> Result<DeclaredUnpackBinding, ProgramError> {
        let Some(layout) = program.set_layout(3) else {
            return Ok(DeclaredUnpackBinding::NotRequired);
        };
        let instance_data = game
            .instance_data
            .as_ref()
            .ok_or(ProgramError::UnsupportedState {
                what: "set 3 has no reflected instance-data backing",
            })?;
        let resident = self.unpack.as_ref().ok_or(ProgramError::UnsupportedState {
            what: "set 3 has no declared unpack backing",
        })?;
        Ok(DeclaredUnpackBinding::Required(resident.group(
            context,
            key,
            instance_data,
            layout,
        )))
    }

    #[cfg(test)]
    pub(crate) fn program_counts(&self, format_id: u16) -> Vec<usize> {
        let programs = self.programs.read();
        let mut counts = BTreeMap::new();
        for key in programs.keys().filter(|key| key.2 == format_id) {
            *counts.entry((key.0, key.3, key.4.clone())).or_insert(0) += 1;
        }
        counts.into_values().collect()
    }
}

impl PreparedObjects {
    /// These objects for a scene that declares `formats`, by id.
    #[must_use]
    pub(crate) fn declaring(
        mut self,
        formats: &[DeclaredVertexFormat],
        unpack: DeclaredUnpack,
    ) -> Self {
        self.declared.formats = formats.to_vec();
        self.declared.unpack = Some(unpack);
        self
    }

    /// The unpack offset and value resident for `level` of `mesh`, for a declared level.
    pub(crate) fn declared_unpack_slot(&self, mesh: usize, level: usize) -> Option<UnpackSlot> {
        self.declared.unpack.as_ref()?.slot(mesh, level)
    }

    /// Prepares the game pipelines of the declared levels in `pairs` that `context` draws.
    ///
    /// # Errors
    /// Fails when the runtime refuses a program, set or pipeline.
    pub(crate) fn prepare_declared_pairs(
        &self,
        context: &Context,
        pairs: &[DeclaredPair],
        filter_alpha: bool,
    ) -> Result<(), ProgramError> {
        for &(pipeline, material, format) in pairs {
            if !self.draws_declared(context, format)
                || (filter_alpha && !self.accepts(context, material))
            {
                continue;
            }
            let (pipeline, _) = self.recorded_as(context, pipeline, material, false);
            self.declared_pipeline(context, pipeline, material, format)?;
        }
        Ok(())
    }

    pub(crate) fn has_declared_materials(&self) -> bool {
        !self.declared.materials.is_empty()
    }

    pub(crate) fn clear_declared_groups(&self) {
        if let Some(unpack) = &self.declared.unpack {
            unpack.groups.write().clear();
        }
    }

    /// Takes the resident geometry that the next installation is checked against.
    pub(crate) fn read_group_geometry(&mut self, geometry: groups::GroupGeometry) {
        self.declared.group_geometry = geometry;
    }

    pub(crate) fn registered_groups(&self) -> Arc<ActiveGroups> {
        self.declared.active.read().clone()
    }

    pub(crate) fn validate_mesh_replacement(
        programs: &GameMaterialPrograms,
        mesh: usize,
        geometry: &groups::GroupGeometry,
    ) -> Result<(), GameProgramError> {
        groups::validate_replacement(programs, mesh, geometry)?;
        groups::refuse_replacement_placements(programs, mesh, geometry)
    }

    pub(crate) fn retain_declared_groups(
        &self,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<(), worldrunner_render_gpu::submission::SubmitError> {
        let active = self.registered_groups();
        if let Some(owner) = &active.owner {
            worldrunner_render_gpu::submission::Publications::retain_lease(
                encoder,
                &owner.lease(),
            )?;
        }
        Ok(())
    }

    pub(crate) fn retain_declared_groups_in(
        &self,
        publications: &worldrunner_render_gpu::submission::Publications,
    ) -> Result<(), worldrunner_render_gpu::submission::SubmitError> {
        let active = self.registered_groups();
        if let Some(owner) = &active.owner {
            publications.retain(&owner.lease())?;
        }
        Ok(())
    }

    /// Installs programs and resolves their declared imports against the resident textures.
    /// Existing programs are retained when validation or import resolution fails.
    ///
    /// # Errors
    /// [`GameProgramError`] for a program whose format the scene does not declare, whose
    /// layout collides with the engine instance stream, or whose declared import names a
    /// resident resource the scene does not hold; nothing changes then.
    pub(crate) fn set_game_programs(
        &mut self,
        programs: &GameMaterialPrograms,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        textures: &[wgpu::Texture],
    ) -> Result<(), GameProgramError> {
        install::set_game_programs(self, programs, device, census, textures)
    }

    /// Resolves every kept declaration against resident textures without changing installed state.
    pub(crate) fn prepare_declared_import_refresh(
        &self,
        textures: &[wgpu::Texture],
    ) -> Result<PreparedImportRefresh, GameProgramError> {
        let mut tables = BTreeMap::new();
        let mut resolutions = Vec::new();
        for (&(format, choice), material) in &self.declared.materials {
            tables.insert(
                (format, choice),
                resolved_tables(
                    &material.program,
                    textures,
                    material.frame_constants.as_ref(),
                    self.palette.as_deref(),
                )?,
            );
            resolutions.extend(declared_imports_of(
                material.program.format_id,
                &material.program.imports,
            ));
        }
        Ok(PreparedImportRefresh {
            tables,
            resolutions,
        })
    }

    /// Installs a fully resolved refresh without a fallible operation.
    pub(crate) fn install_declared_import_refresh(&mut self, prepared: PreparedImportRefresh) {
        for (key, tables) in prepared.tables {
            if let Some(material) = self.declared.materials.get_mut(&key) {
                Arc::make_mut(material).tables = tables;
            }
        }
        self.declared.import_resolutions = prepared.resolutions;
        self.declared.pipelines.get_mut().clear();
        self.declared.programs.get_mut().clear();
    }

    /// The import resolutions of the installed declared programs, for inspection.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn declared_import_resolutions(&self) -> &[ResolvedImport] {
        &self.declared.import_resolutions
    }

    /// The depth modes of the G-buffer contexts that hold declared pipelines.
    #[cfg(test)]
    pub(crate) fn gbuffer_depth_modes(
        &self,
    ) -> std::collections::BTreeSet<crate::renderer::depth::DepthMode> {
        self.declared
            .pipelines
            .read()
            .values()
            .filter_map(|(context, _)| context.gbuffer_depth())
            .collect()
    }

    /// The identities of programs installed for each declared format, for refusal tests.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn installed_programs(&self) -> BTreeMap<(u16, u16), usize> {
        self.declared
            .materials
            .iter()
            .map(|(&id, material)| (id, Arc::as_ptr(material) as usize))
            .collect()
    }

    /// The installed instance backing of declared format `id`, for inspection.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn declared_instance_entry(
        &self,
        id: u16,
    ) -> worldrunner_render_gpu::census::CensusEntry {
        self.declared.materials[&(id, 0)]
            .instance_data
            .as_ref()
            .expect("engine stream backing")
            .entry()
            .clone()
    }

    /// The installed instance backing of declared format `id`.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn declared_instance_buffer(&self, id: u16) -> wgpu::Buffer {
        self.declared.materials[&(id, 0)]
            .instance_data
            .as_ref()
            .expect("engine stream backing")
            .resource()
    }

    /// The installed frame-constant backing of declared format `id`, when the program
    /// declares any frame constants.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn declared_frame_constants_buffer(&self, id: u16) -> Option<wgpu::Buffer> {
        self.declared.materials[&(id, 0)]
            .frame_constants
            .as_ref()
            .map(|constants| constants.buffer.resource())
    }

    /// Whether `context` draws levels of declared format `id`: the casters and the engine
    /// G-buffer do, with a registered program.
    pub(crate) fn draws_declared(&self, context: &Context, id: u16) -> bool {
        (context.is_caster() || context.is_gbuffer())
            && self
                .declared
                .materials
                .get(&(id, 0))
                .is_some_and(|material| {
                    matches!(
                        material.program.streams,
                        crate::object::InstanceStreams::Engine
                            | crate::object::InstanceStreams::EngineAndRecords(_)
                    )
                })
    }

    /// The format a lent scene-mesh level was packed in.
    pub(crate) fn declared_format(&self, id: u16) -> Option<&DeclaredVertexFormat> {
        self.declared.formats.get(usize::from(id))
    }

    pub(crate) fn declared_choice_layout(&self, id: u16, choice: u16) -> &VertexLayoutSpec {
        &self.declared.materials[&(id, choice)].layout
    }

    /// The prepared pipeline of the game program of format `id` for the pair, made on first use.
    ///
    /// # Errors
    /// Fails when the runtime refuses the program, the set or the pipeline.
    pub(crate) fn declared_pipeline(
        &self,
        context: &Context,
        index: usize,
        material: usize,
        id: u16,
    ) -> Result<Arc<PreparedDeclaredPipeline>, ProgramError> {
        self.declared_choice_pipeline(context, index, material, id, DeclaredSelector::default())
    }

    pub(crate) fn declared_choice_pipeline(
        &self,
        context: &Context,
        index: usize,
        material: usize,
        id: u16,
        selector: DeclaredSelector,
    ) -> Result<Arc<PreparedDeclaredPipeline>, ProgramError> {
        let choice = selector.choice;
        let key = (context.id(), index, material, id, selector);
        if let Some((_, ready)) = self.declared.pipelines.read().get(&key) {
            return Ok(ready.clone());
        }
        let game = self.declared.materials[&(id, choice)].clone();
        let made = context.family().with_objects(
            RuntimeTarget {
                device: context.device(),
                authority: &self.authority,
            },
            |runtime| {
                let program =
                    self.declared_program(runtime, context, index, material, (id, choice))?;
                let unpack =
                    self.declared
                        .unpack_binding(context, &program, &game, (id, choice))?;
                Ok::<_, ProgramError>((
                    prepare(
                        runtime,
                        context,
                        (index, material),
                        (&program, &game),
                        selector.two_sided,
                    )?,
                    unpack,
                ))
            },
        )?;
        let made = Arc::new(PreparedDeclaredPipeline {
            pipeline: Arc::new(made.0),
            unpack: made.1,
        });
        let mut pipelines = self.declared.pipelines.write();
        pipelines.retain(|_, (owner, _)| owner.alive());
        pipelines.insert(key, (context.downgrade(), made.clone()));
        Ok(made)
    }

    /// The game program of format `id` for pipeline `index` in `context`, built once per
    /// features and shared by every material's pipeline.
    fn declared_program(
        &self,
        runtime: &ProgramRuntime,
        context: &Context,
        index: usize,
        material: usize,
        (id, choice): (u16, u16),
    ) -> Result<GraphicsProgram, ProgramError> {
        let key = crate::pipeline::material_key(index);
        let skinned = self.declared.formats[usize::from(id)].skinned;
        if skinned && context.previous_transforms() {
            return Err(ProgramError::UnsupportedState {
                what: "skinned geometry in a pass that writes object motion",
            });
        }
        let game = &self.declared.materials[&(id, choice)].program;
        let stages = game.slot_variants.get(&material).unwrap_or(&game.stages);
        let cache = (
            context.id(),
            stage_content_identity(stages),
            id,
            choice,
            context.program_features(key),
        );
        if let Some((_, program)) = self.declared.programs.read().get(&cache) {
            return Ok(program.clone());
        }
        let program = context.declared_program(runtime, key, game, stages)?;
        let mut programs = self.declared.programs.write();
        programs.retain(|_, (owner, _)| owner.alive());
        programs.insert(cache, (context.downgrade(), program.clone()));
        Ok(program)
    }
}

/// Encodes stage source contents and entry points without depending on their Arc allocations.
fn stage_content_identity(stages: &crate::object::GameStageSources) -> Vec<u8> {
    let mut identity = Vec::new();
    for stage in [
        Some(&stages.vertex),
        Some(&stages.fragment),
        stages.masked_caster.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        identity.push(match stage.kind {
            worldrunner_render_program::module::StageKind::Vertex => 0,
            worldrunner_render_program::module::StageKind::Fragment => 1,
            worldrunner_render_program::module::StageKind::Compute => 2,
        });
        identity.extend_from_slice(&(stage.entry_point.len() as u64).to_le_bytes());
        identity.extend_from_slice(stage.entry_point.as_bytes());
        match &stage.source {
            worldrunner_render_program::module::StageSource::Wgsl(source) => {
                identity.push(0);
                identity.extend_from_slice(&(source.len() as u64).to_le_bytes());
                identity.extend_from_slice(source.as_bytes());
            }
            worldrunner_render_program::module::StageSource::SpirV(words) => {
                identity.push(1);
                identity.extend_from_slice(&(words.len() as u64).to_le_bytes());
                for word in words.iter() {
                    identity.extend_from_slice(&word.to_le_bytes());
                }
            }
        }
    }
    identity
}

fn slot_offset(slot: usize, stride: u32) -> Result<u32, DrawError> {
    slot.checked_mul(stride as usize)
        .and_then(|offset| u32::try_from(offset).ok())
        .ok_or(DrawError::DeclaredUnpackSlot { slot })
}

fn prepare(
    runtime: &mut ProgramRuntime,
    context: &Context,
    (index, material): (usize, usize),
    (program, game): (&GraphicsProgram, &DeclaredMaterial),
    two_sided: bool,
) -> Result<PreparedPipeline, ProgramError> {
    let mut owners: Vec<Keepalive> = Vec::new();
    let set: Option<PreparedSet> = if program.set_layout(1).is_some() {
        let table = game
            .pipeline_table(material)
            .ok_or(ProgramError::UnsupportedState {
                what: "a game material program has no set-1 imports for this material",
            })?;
        owners.push(table.clone());
        Some(runtime.prepare_set(program, 1, &table, owners.clone())?)
    } else {
        None
    };
    let sets: Vec<&PreparedSet> = set.iter().collect();
    let state = draw_state(context, &game.program, index, two_sided);
    runtime.prepare_pipeline(
        &PipelineDraw {
            program,
            state: &state,
            layout: &game.layout,
            bindings: &[],
            imports: &[],
            sets: &sets,
            owners: &owners,
        },
        context.signature()?,
    )
}

/// The render state of the draws of `program` through pipeline `index` in `context`.
fn draw_state(
    context: &Context,
    program: &GameMaterialProgram,
    index: usize,
    two_sided: bool,
) -> worldrunner_render_program::state::RenderState {
    let mut state = context.state(crate::pipeline::material_key(index));
    if !context.is_caster() {
        apply_gbuffer_cull(&mut state, program.gbuffer_cull);
        if two_sided {
            state.raster.cull = None;
        }
    }
    super::mirror(&mut state, index);
    state
}

fn apply_gbuffer_cull(
    state: &mut worldrunner_render_program::state::RenderState,
    mode: GameCullMode,
) {
    use wgpu::Face;
    match mode {
        GameCullMode::Material => {}
        GameCullMode::None => state.raster.cull = None,
        GameCullMode::Front => state.raster.cull = Some(Face::Front),
        GameCullMode::Back => state.raster.cull = Some(Face::Back),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod slot_tests {
    use super::slot_offset;

    #[test]
    fn unpack_offsets_cover_the_last_uniform_value_and_refuse_the_next() {
        assert!(matches!(slot_offset(0x00ff_ffff, 256), Ok(0xffff_ff00)));
        assert!(matches!(
            slot_offset(0x0100_0000, 256),
            Err(super::DrawError::DeclaredUnpackSlot { slot: 0x0100_0000 })
        ));
    }
}
