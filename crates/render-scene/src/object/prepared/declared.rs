//! Game material programs, which the objects draw the levels of a game-declared vertex format
//! with. A game registers one per declared format; until it does, nothing draws those levels.
mod imports;
use imports::resolved_tables;
use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_plan::DeclaredVertexFormat;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::{
    GraphicsProgram, ImportTable, Keepalive, PipelineDraw, PreparedPipeline, PreparedSet,
    ProgramRuntime, VertexLayoutSpec,
};
use worldrunner_render_program::variant::FeatureSet;

use super::PreparedObjects;
use crate::draw::DrawError;
use crate::object::declared_layout::declared_layout;
use crate::object::program::{Context, WeakContext};
use crate::object::{GameMaterialProgram, GameMaterialPrograms};
use crate::terrain::program::RuntimeTarget;

/// A game program with the scene's format it reads, the vertex layout made from that format and
/// the set-1 imports of each scene material it draws.
#[derive(Clone)]
pub(crate) struct DeclaredMaterial {
    program: GameMaterialProgram,
    instance_data: worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
    layout: VertexLayoutSpec,
    tables: BTreeMap<usize, Arc<ImportTable>>,
}

/// The set-1 tables of every installed program, resolved again and not yet installed.
pub(crate) struct PreparedImportRefresh {
    tables: BTreeMap<u16, BTreeMap<usize, Arc<ImportTable>>>,
}

/// The context, pipeline index, material and declared format of a prepared declared pipeline.
type DeclaredKey = (u64, usize, usize, u16);

/// The context, declared format and program features of a built declared program.
type ProgramKey = (u64, u16, FeatureSet);

/// The declared formats of the scene and the programs registered for them.
#[derive(Default)]
pub(crate) struct Declared {
    formats: Vec<DeclaredVertexFormat>,
    materials: BTreeMap<u16, Arc<DeclaredMaterial>>,
    pipelines: parking_lot::RwLock<BTreeMap<DeclaredKey, (WeakContext, Arc<PreparedPipeline>)>>,
    /// One program per context, format and features, which every material's pipeline shares.
    programs: parking_lot::RwLock<BTreeMap<ProgramKey, (WeakContext, GraphicsProgram)>>,
    unpack: Option<DeclaredUnpack>,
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
    /// The declared format cannot be read beside the engine's instance stream.
    #[error("declared vertex format {format}: {source}")]
    Layout {
        format: u16,
        #[source]
        source: ProgramError,
    },
    /// Declared placement indices share instance lanes with engine foliage parameters.
    #[error("declared game material programs cannot be registered for a scene with engine foliage")]
    EngineFoliage,
    /// A declared import names a texture the resident scene does not hold.
    #[error(
        "declared import {semantic} names resident texture {texture}, beyond the resident texture table"
    )]
    UnknownResidentTexture { semantic: String, texture: u32 },
    /// The instance data does not fit the device's memory budget.
    #[error(transparent)]
    Memory(#[from] worldrunner_render_gpu::census::MemoryRefusal),
}

impl std::fmt::Debug for Declared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Declared")
            .field("formats", &self.formats.len())
            .field("programs", &self.materials.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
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

    pub(crate) fn clear_declared_groups(&self) {
        if let Some(unpack) = &self.declared.unpack {
            unpack.groups.write().clear();
        }
    }

    pub(crate) fn declared_unpack_group(&self, context: &Context, format: u16) -> wgpu::BindGroup {
        self.declared
            .unpack
            .as_ref()
            .expect("declared unpack resident")
            .groups
            .read()[&(context.id(), format)]
            .1
            .clone()
    }

    /// Takes `programs` as the ones declared levels draw with, replacing any registered before,
    /// and forgets the pipelines made from those.
    ///
    /// # Errors
    /// [`GameProgramError`] for a program whose format the scene does not declare, whose
    /// layout collides with the engine instance stream, or whose declared import names a
    /// texture the scene does not hold; nothing changes then.
    pub(crate) fn set_game_programs(
        &mut self,
        programs: &GameMaterialPrograms,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        textures: &[wgpu::Texture],
    ) -> Result<(), GameProgramError> {
        let mut materials = BTreeMap::new();
        for (&id, program) in programs.iter() {
            let format = self
                .declared
                .formats
                .get(usize::from(id))
                .ok_or(GameProgramError::UnknownFormat(id))?
                .clone();
            let layout = declared_layout(&format)
                .map_err(|source| GameProgramError::Layout { format: id, source })?;
            let tables = resolved_tables(program, textures)?;
            let contents = if program.instance_data.is_empty() {
                &[0_u8; 16][..]
            } else {
                &program.instance_data
            };
            let instance_data = census.create_buffer_init(
                device,
                "declared instance data",
                worldrunner_render_gpu::census::ResourceClass::Instance,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("declared instance data"),
                    contents,
                    usage: wgpu::BufferUsages::STORAGE,
                },
            )?;
            materials.insert(
                id,
                Arc::new(DeclaredMaterial {
                    program: program.clone(),
                    instance_data,
                    layout,
                    tables,
                }),
            );
        }
        self.declared.materials = materials;
        self.clear_declared_groups();
        self.declared.pipelines.get_mut().clear();
        self.declared.programs.get_mut().clear();
        Ok(())
    }

    pub(crate) fn has_declared_materials(&self) -> bool {
        !self.declared.materials.is_empty()
    }

    /// Resolves the declared imports of the installed programs against `textures`, changing
    /// nothing.
    ///
    /// # Errors
    /// [`GameProgramError::UnknownResidentTexture`] for an import `textures` does not hold.
    pub(crate) fn prepare_declared_import_refresh(
        &self,
        textures: &[wgpu::Texture],
    ) -> Result<PreparedImportRefresh, GameProgramError> {
        let tables = self
            .declared
            .materials
            .iter()
            .map(|(&format, material)| Ok((format, resolved_tables(&material.program, textures)?)))
            .collect::<Result<_, GameProgramError>>()?;
        Ok(PreparedImportRefresh { tables })
    }

    /// Installs resolved tables and forgets the pipelines that bound the earlier ones.
    pub(crate) fn install_declared_import_refresh(&mut self, prepared: PreparedImportRefresh) {
        for (format, tables) in prepared.tables {
            if let Some(material) = self.declared.materials.get_mut(&format) {
                Arc::make_mut(material).tables = tables;
            }
        }
        self.declared.pipelines.get_mut().clear();
    }

    /// Whether `context` draws levels of declared format `id`: the casters and the engine
    /// G-buffer do, with a registered program.
    pub(crate) fn draws_declared(&self, context: &Context, id: u16) -> bool {
        (context.is_caster() || context.is_gbuffer()) && self.declared.materials.contains_key(&id)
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
    ) -> Result<Arc<PreparedPipeline>, ProgramError> {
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
                let program = self.declared_program(runtime, context, index, id)?;
                let layout = program.set_layout(3).expect("declared unpack set");
                self.declared
                    .unpack
                    .as_ref()
                    .expect("declared unpack resident")
                    .group(context, id, &game.instance_data, layout);
                prepare(runtime, context, (index, material), (&program, &game))
            },
        )?;
        let made = Arc::new(made);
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
        id: u16,
    ) -> Result<GraphicsProgram, ProgramError> {
        let key = crate::pipeline::material_key(index);
        let cache = (context.id(), id, context.program_features(key));
        if let Some((_, program)) = self.declared.programs.read().get(&cache) {
            return Ok(program.clone());
        }
        let game = &self.declared.materials[&id].program;
        let program = context.declared_program(runtime, key, game)?;
        let mut programs = self.declared.programs.write();
        programs.retain(|_, (owner, _)| owner.alive());
        programs.insert(cache, (context.downgrade(), program.clone()));
        Ok(program)
    }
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
