//! Game material programs, which the objects draw the levels of a game-declared vertex format
//! with. A game registers one per declared format; until it does, nothing draws those levels.
mod group_checks;
pub(crate) mod groups;
mod imports;
mod inputs;
mod install;
mod validation;
use imports::{declared_imports_of, resolved_tables};
use std::collections::BTreeMap;
use std::sync::Arc;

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
}

#[derive(Clone)]
pub(crate) struct FrameConstants {
    buffer: worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
    blocks: BTreeMap<u32, (u64, u64)>,
}

pub(crate) struct PreparedImportRefresh {
    tables: BTreeMap<u16, BTreeMap<usize, Arc<ImportTable>>>,
    resolutions: Vec<ResolvedImport>,
}
/// The context, pipeline index, material and declared format of a prepared declared pipeline.
type DeclaredKey = (u64, usize, usize, u16);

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
type ProgramKey = (u64, Vec<u8>, u16, FeatureSet);

/// The declared formats of the scene and the programs registered for them.
#[derive(Default)]
pub(crate) struct Declared {
    formats: Vec<DeclaredVertexFormat>,
    materials: BTreeMap<u16, Arc<DeclaredMaterial>>,
    pipelines:
        parking_lot::RwLock<BTreeMap<DeclaredKey, (WeakContext, Arc<PreparedDeclaredPipeline>)>>,
    /// One program per context, stage content, format and features, shared by equal material variants.
    programs: parking_lot::RwLock<BTreeMap<ProgramKey, (WeakContext, GraphicsProgram)>>,
    unpack: Option<DeclaredUnpack>,
    /// The resident imports the installed programs resolved, in installation order.
    import_resolutions: Vec<ResolvedImport>,
    /// The resident geometry as of the latest installation.
    group_geometry: groups::GroupGeometry,
    groups: Vec<groups::PreparedGroup>,
    group_owner: Option<
        worldrunner_render_gpu::submission::FrameOwner<
            Vec<worldrunner_render_gpu::census::CensusEntry>,
        >,
    >,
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

impl Drop for Declared {
    fn drop(&mut self) {
        if let Some(owner) = self.group_owner.take() {
            owner.detach();
        }
    }
}

/// A pipeline index, a material and the declared format of the level drawn with them.
pub(crate) type DeclaredPair = (usize, usize, u16);

/// The offset of a declared level's unpack slot and the value written there.
pub(crate) type UnpackSlot = (u32, [f32; 4]);

/// The aligned uniform slots and their scene-wide offsets.
#[derive(Debug)]
pub(crate) struct DeclaredUnpack {
    buffer: worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
    /// The offset and value of each declared level, by mesh and level.
    slots: Vec<Vec<Option<UnpackSlot>>>,
    groups: parking_lot::RwLock<BTreeMap<(u64, u16), (WeakContext, wgpu::BindGroup)>>,
}

impl DeclaredUnpack {
    pub(crate) fn new(
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        scene: &worldrunner_render_plan::RenderScene,
    ) -> Result<Self, DrawError> {
        let stride = 16_u32.next_multiple_of(device.limits().min_uniform_buffer_offset_alignment);
        let mut slots = Vec::new();
        let mut values = Vec::new();
        for mesh in scene.geometry().meshes() {
            let mut levels = Vec::new();
            for lod in mesh.lods() {
                let slot = lod
                    .declared_vertices()
                    .map(|vertices| {
                        let value = vertices.unpack.unwrap_or([1.0; 4]);
                        let offset = slot_offset(values.len(), stride)?;
                        values.push(value);
                        Ok::<_, DrawError>((offset, value))
                    })
                    .transpose()?;
                levels.push(slot);
            }
            slots.push(levels);
        }
        if values.is_empty() {
            values.push([1.0; 4]);
        }
        let mut bytes = Vec::new();
        for value in values {
            bytes.extend(value.into_iter().flat_map(f32::to_le_bytes));
            bytes.resize(bytes.len().next_multiple_of(stride as usize), 0);
        }
        let buffer = census.create_buffer_init(
            device,
            "declared level unpack",
            worldrunner_render_gpu::census::ResourceClass::Uniform,
            &wgpu::util::BufferInitDescriptor {
                label: Some("declared level unpack"),
                contents: &bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            },
        )?;
        Ok(Self {
            buffer,
            slots,
            groups: parking_lot::RwLock::default(),
        })
    }

    /// The offset and value of the slot of `level` of `mesh`, for a declared level.
    pub(crate) fn slot(&self, mesh: usize, level: usize) -> Option<UnpackSlot> {
        self.slots.get(mesh)?.get(level).copied().flatten()
    }

    fn group(
        &self,
        context: &Context,
        format: u16,
        instance_data: &wgpu::Buffer,
        layout: &wgpu::BindGroupLayout,
    ) -> wgpu::BindGroup {
        let key = (context.id(), format);
        if let Some((_, group)) = self.groups.read().get(&key) {
            return group.clone();
        }
        let group = context
            .device()
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("declared level unpack"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.buffer,
                            offset: 0,
                            size: std::num::NonZeroU64::new(16),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: instance_data.as_entire_binding(),
                    },
                ],
            });
        self.groups
            .write()
            .insert(key, (context.downgrade(), group.clone()));
        group
    }
}

/// A game program the scene cannot draw with.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GameProgramError {
    /// The scene declares no vertex format of this id.
    #[error(
        "game material program for declared vertex format {0}, which the scene does not declare"
    )]
    UnknownFormat(u16),
    /// A declared shader input has no compatible vertex attribute supplier.
    #[error(
        "declared vertex format {format}, material slot {}, entry point {entry_point}, field {field}: {reason}",
        slot_label(.slot.as_ref())
    )]
    VertexInput {
        format: u16,
        slot: Option<usize>,
        entry_point: String,
        field: String,
        reason: String,
    },
    /// A declared vertex or instance stream violates its input layout contract.
    #[error(
        "declared vertex format {format}, material slot {}, entry point {entry_point}, field {field}: {reason}",
        slot_label(.slot.as_ref())
    )]
    StreamLayout {
        format: u16,
        slot: Option<usize>,
        entry_point: String,
        field: String,
        reason: String,
    },
    /// A group names a format with no registered program.
    #[error("instance group format {0} has no registered program")]
    GroupWithoutProgram(u16),
    /// Group ids are unique within a registration.
    #[error("instance group id {0} is registered more than once")]
    DuplicateGroup(u64),
    /// An update names a group that is not registered.
    #[error("instance group {group} is not registered")]
    UnknownGroup { group: u64 },
    /// An update for one format names a group of another.
    #[error("instance group {group} has format {registered}, not {format}")]
    GroupFormat {
        group: u64,
        registered: u16,
        format: u16,
    },
    /// A group program must consume records rather than engine instance data.
    #[error("instance group format {format} does not use a records stream")]
    GroupProgramStreams { format: u16 },
    /// The group material is absent from the scene.
    #[error("instance group {group} references absent material {material}")]
    GroupMaterial { group: u64, material: usize },
    /// A group program declares set 1 without imports for its material.
    #[error("instance group {group} has no set-1 import table for material {material}")]
    GroupMaterialImports { group: u64, material: usize },
    /// The group mesh is absent from the scene.
    #[error("instance group {group} references absent mesh {mesh}")]
    GroupMesh { group: u64, mesh: usize },
    /// The group level is absent from its mesh.
    #[error("instance group {group} references absent level {level} on mesh {mesh}")]
    GroupLevel {
        group: u64,
        mesh: usize,
        level: usize,
    },
    /// The group's target level uses a different declared format.
    #[error("instance group {group} level does not use format {format}")]
    GroupLevelFormat { group: u64, format: u16 },
    /// The group's index range is empty, reversed or out of range.
    #[error("instance group {group} has invalid indices {start}..{end}")]
    GroupIndices { group: u64, start: u32, end: u32 },
    /// The group's record byte length does not match its count and stride.
    #[error("instance group {group} has {actual} record bytes, expected {expected}")]
    GroupRecordLength {
        group: u64,
        expected: usize,
        actual: usize,
    },
    /// The group's count and record stride overflow the host address space.
    #[error("instance group {group} record byte count overflows")]
    GroupRecordSizeOverflow { group: u64 },
    /// The group's world bounds are inverted or non-finite.
    #[error("instance group {group} has invalid bounds")]
    GroupBounds { group: u64 },
    /// A set-three group needs a resident unpack range for its selected level.
    #[error("instance group {group} has no set-three unpack range for its selected level")]
    GroupUnpackMissing { group: u64 },
    /// A scene placement cannot use a records-only format.
    #[error("format {format} has an ordinary placement on mesh {mesh}")]
    RecordsPlacement { format: u16, mesh: usize },
    /// Returned when a scene with engine foliage is offered declared game programs, because those programs cannot replace foliage materials safely.
    #[error("declared game material programs cannot be registered for a scene with engine foliage")]
    EngineFoliage,
    /// A declared import names a texture the resident scene does not hold.
    #[error(
        "declared import {semantic} names resident texture {texture}, beyond the resident texture table"
    )]
    UnknownResidentTexture { semantic: String, texture: u32 },
    /// A declared palette import has no resident scene palette.
    #[error("declared skin palette import {semantic} requires a scene with skin poses")]
    MissingResidentSkinPalette { semantic: String },
    /// A declared frame constant index must identify exactly one block.
    #[error("declared vertex format {format} repeats frame constant block {block}")]
    DuplicateFrameConstantBlock { format: u16, block: u32 },
    /// An update names a format with no installed program.
    #[error("game material input update names declared format {0}, which has no installed program")]
    NoProgram(u16),
    /// An update names instance records for a program without an instance-data stream.
    #[error(
        "game material input update names declared format {0}, whose program has no instance data"
    )]
    NoInstanceData(u16),
    /// An update names a frame-constant block the installed program does not declare.
    #[error(
        "game material input update names frame constant block {block} of declared format {format}, which the installed program does not declare"
    )]
    UnknownFrameConstantBlock { format: u16, block: u32 },
    /// An update's bytes do not match the declared size of the block they name.
    #[error(
        "game material input update for frame constant block {block} of declared format {format} carries {got} bytes, but the block declares {declared}"
    )]
    FrameConstantSize {
        format: u16,
        block: u32,
        declared: u32,
        got: usize,
    },
    /// An instance range update does not fit the installed backing.
    #[error(
        "game material input update for declared format {format} rewrites records {first}..{last}, beyond the {installed} records the installed program holds"
    )]
    InstanceRange {
        format: u16,
        first: u32,
        count: u32,
        last: u32,
        installed: usize,
    },
    /// An instance range update's bytes do not match its record count and stride.
    #[error(
        "game material input update for declared format {format} rewrites records {first}..{last} with {got} bytes, but {count} records at stride {stride} need {expected} bytes"
    )]
    InstanceSize {
        format: u16,
        first: u32,
        count: u32,
        last: u32,
        stride: u32,
        expected: usize,
        got: usize,
    },
    /// The instance data does not fit the device's memory budget.
    #[error(transparent)]
    Memory(#[from] worldrunner_render_gpu::census::MemoryRefusal),
}

fn slot_label(slot: Option<&usize>) -> String {
    slot.map_or_else(|| "shared stages".to_owned(), usize::to_string)
}

impl std::fmt::Debug for Declared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Declared")
            .field("formats", &self.formats.len())
            .field("programs", &self.materials.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Declared {
    #[cfg(test)]
    pub(crate) fn program_counts(&self, format_id: u16) -> Vec<usize> {
        let programs = self.programs.read();
        let mut counts = BTreeMap::new();
        for key in programs.keys().filter(|key| key.2 == format_id) {
            *counts.entry((key.0, key.3.clone())).or_insert(0) += 1;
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

    pub(crate) fn registered_groups(&self) -> &[groups::PreparedGroup] {
        &self.declared.groups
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
        if let Some(owner) = &self.declared.group_owner {
            worldrunner_render_gpu::submission::Publications::retain_lease(
                encoder,
                &owner.lease(),
            )?;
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
        for (&format, material) in &self.declared.materials {
            tables.insert(
                format,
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
        for (format, tables) in prepared.tables {
            if let Some(material) = self.declared.materials.get_mut(&format) {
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
    pub(crate) fn installed_programs(&self) -> BTreeMap<u16, usize> {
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
        self.declared.materials[&id]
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
        self.declared.materials[&id]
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
        self.declared.materials[&id]
            .frame_constants
            .as_ref()
            .map(|constants| constants.buffer.resource())
    }

    /// Whether `context` draws levels of declared format `id`: the casters and the engine
    /// G-buffer do, with a registered program.
    pub(crate) fn draws_declared(&self, context: &Context, id: u16) -> bool {
        (context.is_caster() || context.is_gbuffer())
            && self.declared.materials.get(&id).is_some_and(|material| {
                !matches!(
                    material.program.streams,
                    crate::object::InstanceStreams::Records(_)
                )
            })
    }

    /// The format a lent scene-mesh level was packed in.
    pub(crate) fn declared_format(&self, id: u16) -> Option<&DeclaredVertexFormat> {
        self.declared.formats.get(usize::from(id))
    }

    /// The vertex layout a draw of declared format `id` reads with.
    ///
    /// # Panics
    /// When no program is registered for `id`; the walk records no such draw.
    pub(crate) fn declared_layout(&self, id: u16) -> &VertexLayoutSpec {
        &self.declared.materials[&id].layout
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
        let key = (context.id(), index, material, id);
        if let Some((_, ready)) = self.declared.pipelines.read().get(&key) {
            return Ok(ready.clone());
        }
        let game = self.declared.materials[&id].clone();
        let made = context.family().with_objects(
            RuntimeTarget {
                device: context.device(),
                authority: &self.authority,
            },
            |runtime| {
                let program = self.declared_program(runtime, context, index, material, id)?;
                let unpack =
                    if let Some(layout) = program.set_layout(3) {
                        let instance_data =
                            game.instance_data
                                .as_ref()
                                .ok_or(ProgramError::UnsupportedState {
                                    what: "set 3 has no reflected instance-data backing",
                                })?;
                        let resident = self.declared.unpack.as_ref().ok_or(
                            ProgramError::UnsupportedState {
                                what: "set 3 has no declared unpack backing",
                            },
                        )?;
                        DeclaredUnpackBinding::Required(resident.group(
                            context,
                            id,
                            instance_data,
                            layout,
                        ))
                    } else {
                        DeclaredUnpackBinding::NotRequired
                    };
                Ok::<_, ProgramError>((
                    prepare(runtime, context, (index, material), (&program, &game))?,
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
        id: u16,
    ) -> Result<GraphicsProgram, ProgramError> {
        let key = crate::pipeline::material_key(index);
        let skinned = self.declared.formats[usize::from(id)].skinned;
        if skinned && context.previous_transforms() {
            return Err(ProgramError::UnsupportedState {
                what: "skinned geometry in a pass that writes object motion",
            });
        }
        let game = &self.declared.materials[&id].program;
        let stages = game.slot_variants.get(&material).unwrap_or(&game.stages);
        let cache = (
            context.id(),
            stage_content_identity(stages),
            id,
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
) -> Result<PreparedPipeline, ProgramError> {
    let key = crate::pipeline::material_key(index);
    let mut owners: Vec<Keepalive> = Vec::new();
    let set: Option<PreparedSet> = if program.set_layout(1).is_some() {
        let table = game
            .tables
            .get(&material)
            .ok_or(ProgramError::UnsupportedState {
                what: "a game material program has no set-1 imports for this material",
            })?;
        owners.push(table.clone());
        Some(runtime.prepare_set(program, 1, table, owners.clone())?)
    } else {
        None
    };
    let sets: Vec<&PreparedSet> = set.iter().collect();
    let mut state = context.state(key);
    if !context.is_caster() {
        apply_gbuffer_cull(&mut state, game.program.gbuffer_cull);
    }
    super::mirror(&mut state, index);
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
