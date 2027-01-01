//! Uniform blocks of instance groups: their sizes, their contents and the set 1 each group binds.
use std::collections::BTreeMap;
use std::sync::Arc;

use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};
use worldrunner_render_program::binding::{BindingSource, EngineSemantic, ResourceKind};
use worldrunner_render_program::module::StageProgram;

use super::groups::{PreparedGroup, PreparedGroupRecords};
use super::install::parsed_stages;
use super::{
    Context, DeclaredMaterial, GameMaterialProgram, GameMaterialPrograms, GameProgramError, Import,
    ImportTable, PreparedObjects, PreparedSet, ProgramError, RuntimeTarget, WeakContext,
};
use crate::object::{GroupData, InstanceGroup, InstanceStreams};

/// The byte size of each uniform block a vertex-only program reads, by format and choice.
#[derive(Default)]
pub(crate) struct GroupBlocks(BTreeMap<(u16, u16), BTreeMap<EngineSemantic, usize>>);

impl GroupBlocks {
    /// Reads the block sizes from the stages of `programs`.
    pub(super) fn of(programs: &GameMaterialPrograms) -> Result<Self, GameProgramError> {
        programs
            .iter()
            .filter(|(_, program)| program.streams == InstanceStreams::VertexOnly)
            .map(|(&key, program)| Ok((key, program_blocks(key.0, program)?)))
            .collect::<Result<_, GameProgramError>>()
            .map(Self)
    }

    /// The size of the block that `prefix` starts, once the prefix is known to fit it.
    pub(super) fn block_of(
        &self,
        group: &InstanceGroup,
        semantic: &EngineSemantic,
        prefix: &[u8],
    ) -> Result<usize, GameProgramError> {
        let block = self
            .0
            .get(&(group.format, group.choice))
            .and_then(|blocks| blocks.get(semantic))
            .copied()
            .ok_or_else(|| GameProgramError::UnknownUniformSemantic {
                group: group.id,
                semantic: semantic.name().to_owned(),
            })?;
        if !prefix.len().is_multiple_of(4) {
            return Err(GameProgramError::UniformPrefixUnaligned {
                group: group.id,
                prefix: prefix.len(),
            });
        }
        if prefix.len() > block {
            return Err(GameProgramError::UniformPrefixTooLong {
                group: group.id,
                prefix: prefix.len(),
                block,
            });
        }
        Ok(block)
    }

    /// The zeroed block that the pipelines of program `key` are prepared with, or `None` when
    /// the program reads no group block.
    pub(super) fn zeroed(
        &self,
        key: (u16, u16),
        device: &wgpu::Device,
        census: &MemoryCensus,
    ) -> Result<Option<ZeroedBlocks>, GameProgramError> {
        let Some(blocks) = self.0.get(&key).filter(|blocks| !blocks.is_empty()) else {
            return Ok(None);
        };
        let size = blocks.values().copied().max().unwrap_or_default() as u64;
        let buffer = census.create_buffer(
            device,
            "declared group block layout",
            ResourceClass::Uniform,
            &wgpu::BufferDescriptor {
                label: Some("declared group block layout"),
                size: size.next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT),
                usage: wgpu::BufferUsages::UNIFORM,
                mapped_at_creation: false,
            },
        )?;
        Ok(Some(ZeroedBlocks {
            buffer,
            semantics: blocks.keys().cloned().collect(),
        }))
    }
}

/// The largest size any stage or the declared layout gives each set-1 uniform block.
fn program_blocks(
    id: u16,
    program: &GameMaterialProgram,
) -> Result<BTreeMap<EngineSemantic, usize>, GameProgramError> {
    let stages = parsed_stages(id, program).collect::<Result<Vec<_>, _>>()?;
    let mut blocks = BTreeMap::new();
    for binding in &program.material_layout.bindings {
        let (BindingSource::Engine(semantic), ResourceKind::Uniform { min_size }) =
            (&binding.source, &binding.kind)
        else {
            continue;
        };
        if binding.at.set != 1 {
            continue;
        }
        let bytes = stages
            .iter()
            .flat_map(StageProgram::reflected)
            .filter(|resource| resource.set == 1 && resource.binding == binding.at.binding)
            .map(|resource| resource.min_size)
            .fold(*min_size, u64::max);
        let bytes = usize::try_from(bytes).expect("a uniform block fits the address space");
        if bytes > 0 {
            let held = blocks.entry(semantic.clone()).or_insert(bytes);
            *held = bytes.max(*held);
        }
    }
    Ok(blocks)
}

/// `prefix` followed by zeros up to `block` bytes.
pub(super) fn filled_block(prefix: &[u8], block: usize) -> Vec<u8> {
    let mut bytes = prefix.to_vec();
    bytes.resize(block, 0);
    bytes
}

/// Stands in for the group blocks of a program in its shared pipelines, so that no cached
/// pipeline holds the buffer of one group.
#[derive(Clone)]
pub(super) struct ZeroedBlocks {
    buffer: Tracked<wgpu::Buffer>,
    semantics: Vec<EngineSemantic>,
}

impl DeclaredMaterial {
    /// Whether every group of the program needs the imports of its material. A group fills one
    /// semantic with its own block, so a program that reads nothing else draws any material.
    pub(super) fn needs_material_imports(&self) -> bool {
        let bindings = &self.program.material_layout.bindings;
        let Some(first) = bindings.first() else {
            return false;
        };
        let own_block = matches!(
            (&first.source, &self.zeroed_blocks),
            (BindingSource::Engine(semantic), Some(zeroed)) if zeroed.semantics.contains(semantic)
        );
        !own_block
            || bindings
                .iter()
                .any(|binding| binding.source != first.source)
    }

    /// The set-1 imports the pipelines of `material` are prepared with.
    pub(super) fn pipeline_table(&self, material: usize) -> Option<Arc<ImportTable>> {
        let table = self.tables.get(&material);
        let Some(zeroed) = &self.zeroed_blocks else {
            return table.cloned();
        };
        let mut filled = table.map_or_else(ImportTable::new, |table| (**table).clone());
        for semantic in &zeroed.semantics {
            if filled.get(semantic).is_none() {
                filled.insert(Import::buffer(semantic.clone(), zeroed.buffer.resource()));
            }
        }
        Some(Arc::new(filled))
    }
}

/// The set 1 of one group in one context, with the material imports it was made from.
pub(super) struct GroupSet {
    context: WeakContext,
    table: Option<Arc<ImportTable>>,
    set: Arc<PreparedSet>,
}

impl GroupSet {
    /// Whether the set still holds the imports of `table`. A refresh replaces the table.
    fn made_from(&self, table: Option<&Arc<ImportTable>>) -> bool {
        match (&self.table, table) {
            (Some(held), Some(table)) => Arc::ptr_eq(held, table),
            (None, None) => true,
            _ => false,
        }
    }
}

/// The sets of one group, by context and material.
pub(super) type GroupSets = parking_lot::RwLock<BTreeMap<(u64, usize), GroupSet>>;

impl PreparedObjects {
    /// The set 1 that draws of `prepared` bind over the one of their pipeline, made on first use.
    /// `None` for a records group and for a group without instances.
    ///
    /// # Errors
    /// Fails when the runtime refuses the program or the set.
    pub(crate) fn group_set(
        &self,
        context: &Context,
        index: usize,
        prepared: &PreparedGroup,
    ) -> Result<Option<Arc<PreparedSet>>, ProgramError> {
        let group = &prepared.group;
        let (GroupData::Uniform { semantic, .. }, PreparedGroupRecords::Block(block)) =
            (&group.data, &prepared.records)
        else {
            return Ok(None);
        };
        let program = (group.format, group.choice);
        let material = group.draw.material;
        let table = self.declared.materials[&program].tables.get(&material);
        let key = (context.id(), material);
        if let Some(held) = prepared.sets.read().get(&key)
            && held.made_from(table)
        {
            return Ok(Some(held.set.clone()));
        }
        let mut filled = table.map_or_else(ImportTable::new, |table| (**table).clone());
        filled.insert(Import::buffer(semantic.clone(), block.buffer().resource()));
        let target = RuntimeTarget {
            device: context.device(),
            authority: &self.authority,
        };
        let made = context.family().with_objects(target, |runtime| {
            let program = self.declared_program(runtime, context, index, material, program)?;
            if program.set_layout(1).is_none() {
                return Ok(None);
            }
            runtime
                .prepare_set(&program, 1, &filled, Vec::new())
                .map(Some)
        })?;
        let Some(set) = made.map(Arc::new) else {
            return Ok(None);
        };
        let mut sets = prepared.sets.write();
        sets.retain(|_, held| held.context.alive());
        sets.insert(
            key,
            GroupSet {
                context: context.downgrade(),
                table: table.cloned(),
                set: set.clone(),
            },
        );
        Ok(Some(set))
    }
}
