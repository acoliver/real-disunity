use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_program::binding::BindingSource;

use super::GameProgramError;
use super::pool::{BlockPool, GroupBlock};
use super::uniform::{GroupBlocks, GroupSets, filled_block};
use crate::object::{
    GameMaterialInputUpdate, GameMaterialProgram, GameMaterialPrograms, GroupData, InstanceGroup,
    InstanceStreams,
};

/// What the group and placement checks read of the resident scene.
#[derive(Default)]
pub(crate) struct GroupGeometry {
    /// The levels of each mesh, in mesh and level order.
    pub(crate) levels: Vec<Vec<LevelShape>>,
    /// The meshes that have a placement.
    pub(crate) placed: BTreeSet<usize>,
    /// How many materials are resident.
    pub(crate) materials: usize,
}

/// The declared format and index count of one mesh level.
#[derive(Clone, Copy)]
pub(crate) struct LevelShape {
    pub(crate) format: Option<u16>,
    pub(crate) indices: u32,
}

/// The buffer of a group: its instance records or its uniform block.
#[derive(Clone)]
pub(crate) enum PreparedGroupRecords {
    Empty,
    Resident(worldrunner_render_gpu::census::Tracked<wgpu::Buffer>),
    Block(Arc<GroupBlock>),
}

#[derive(Clone)]
pub(crate) struct PreparedGroup {
    pub(crate) group: InstanceGroup,
    pub(crate) records: PreparedGroupRecords,
    /// The record bytes that the last submitted frame left in the buffer.
    uploaded: Arc<parking_lot::RwLock<Arc<[u8]>>>,
    /// The set 1 of a uniform group in each context that draws it.
    pub(super) sets: Arc<GroupSets>,
}

impl PreparedGroup {
    /// Whether these buffers serve `group` as it is now. A block that is still owed is staged
    /// with the next frame; records of a selected group are not.
    fn still_holds(&self, group: &InstanceGroup) -> bool {
        same_group(&self.group, group)
            && (!matches!(self.records, PreparedGroupRecords::Resident(_))
                || *self.uploaded.read() == group_record_arc(group))
    }
}

pub(super) fn validate_list(
    groups: &[InstanceGroup],
    programs: &GameMaterialPrograms,
    blocks: &GroupBlocks,
    geometry: &GroupGeometry,
) -> Result<(), GameProgramError> {
    let mut ids = BTreeSet::new();
    for group in groups {
        if !ids.insert(group.id) {
            return Err(GameProgramError::DuplicateGroup(group.id));
        }
        check_group(group, programs, blocks, geometry)?;
    }
    Ok(())
}

/// Whether both lists hold the same prepared groups in the same order.
fn same_prepared(left: &[Arc<PreparedGroup>], right: &[Arc<PreparedGroup>]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(a, b)| Arc::ptr_eq(a, b))
}

fn same_group(left: &InstanceGroup, right: &InstanceGroup) -> bool {
    if left.id != right.id
        || left.format != right.format
        || left.choice != right.choice
        || left.bounds != right.bounds
        || left.count != right.count
        || left.draw != right.draw
    {
        return false;
    }
    match (&left.data, &right.data) {
        (GroupData::Records(a), GroupData::Records(b)) => Arc::ptr_eq(a, b) || a == b,
        (
            GroupData::Uniform {
                semantic: a_semantic,
                prefix: a,
            },
            GroupData::Uniform {
                semantic: b_semantic,
                prefix: b,
            },
        ) => a_semantic == b_semantic && (Arc::ptr_eq(a, b) || a == b),
        _ => false,
    }
}

pub(super) fn prepare_list(
    groups: &[InstanceGroup],
    blocks: &GroupBlocks,
    pool: &Arc<BlockPool>,
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) -> Result<Vec<PreparedGroup>, GameProgramError> {
    groups
        .iter()
        .map(|group| prepare_group(group, blocks, pool, device, census))
        .collect()
}

fn prepare_group(
    group: &InstanceGroup,
    blocks: &GroupBlocks,
    pool: &Arc<BlockPool>,
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) -> Result<PreparedGroup, GameProgramError> {
    let records = match &group.data {
        _ if group.count == 0 => PreparedGroupRecords::Empty,
        GroupData::Records(records) => {
            let label = "declared instance group records";
            PreparedGroupRecords::Resident(census.create_buffer_init(
                device,
                label,
                ResourceClass::Instance,
                &wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: records,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                },
            )?)
        }
        GroupData::Uniform { semantic, prefix } => {
            let size = blocks.block_of(group, semantic, prefix)?;
            let contents = filled_block(prefix, size.next_multiple_of(4));
            PreparedGroupRecords::Block(pool.block(contents, device, census)?)
        }
    };
    Ok(PreparedGroup {
        group: group.clone(),
        records,
        uploaded: Arc::new(parking_lot::RwLock::new(group_record_arc(group))),
        sets: Arc::default(),
    })
}

fn check_group(
    group: &InstanceGroup,
    programs: &GameMaterialPrograms,
    blocks: &GroupBlocks,
    geometry: &GroupGeometry,
) -> Result<(), GameProgramError> {
    let program = programs.get_choice(group.format, group.choice).ok_or(
        GameProgramError::GroupWithoutChoice {
            group: group.id,
            format: group.format,
            choice: group.choice,
        },
    )?;
    check_program(group, program)?;
    check_material(group, program, geometry.materials)?;
    check_level(group, geometry)?;
    check_data(group, program, blocks)?;
    check_bounds(group)
}

fn check_program(
    group: &InstanceGroup,
    program: &GameMaterialProgram,
) -> Result<(), GameProgramError> {
    match (&group.data, &program.streams) {
        (GroupData::Records(_), InstanceStreams::Records(_))
        | (GroupData::Uniform { .. }, InstanceStreams::VertexOnly) => Ok(()),
        (_, streams) if streams.groups_only() => {
            Err(GameProgramError::GroupDataStreams { group: group.id })
        }
        _ => Err(GameProgramError::GroupProgramStreams {
            format: group.format,
        }),
    }
}

fn check_material(
    group: &InstanceGroup,
    program: &GameMaterialProgram,
    count: usize,
) -> Result<(), GameProgramError> {
    if group.draw.material >= count {
        return Err(GameProgramError::GroupMaterial {
            group: group.id,
            material: group.draw.material,
        });
    }
    if reads_material_imports(group, program)
        && !program.materials.contains_key(&group.draw.material)
        && !program.imports.contains_key(&group.draw.material)
    {
        return Err(GameProgramError::GroupMaterialImports {
            group: group.id,
            material: group.draw.material,
        });
    }
    Ok(())
}

/// Whether set 1 of `program` has a binding that the group's own block does not fill.
fn reads_material_imports(group: &InstanceGroup, program: &GameMaterialProgram) -> bool {
    let own = match &group.data {
        GroupData::Records(_) => None,
        GroupData::Uniform { semantic, .. } => Some(semantic),
    };
    program.material_layout.bindings.iter().any(|binding| {
        !matches!(&binding.source, BindingSource::Engine(semantic) if Some(semantic) == own)
    })
}

fn check_level(group: &InstanceGroup, geometry: &GroupGeometry) -> Result<(), GameProgramError> {
    let mesh = geometry
        .levels
        .get(group.draw.mesh)
        .ok_or(GameProgramError::GroupMesh {
            group: group.id,
            mesh: group.draw.mesh,
        })?;
    let lod = mesh
        .get(group.draw.level)
        .ok_or(GameProgramError::GroupLevel {
            group: group.id,
            mesh: group.draw.mesh,
            level: group.draw.level,
        })?;
    if lod.format != Some(group.format) {
        return Err(GameProgramError::GroupLevelFormat {
            group: group.id,
            format: group.format,
        });
    }
    let indices = &group.draw.indices;
    if indices.start >= indices.end || indices.end > lod.indices {
        return Err(GameProgramError::GroupIndices {
            group: group.id,
            start: indices.start,
            end: indices.end,
        });
    }
    Ok(())
}

/// Checks the byte length of the group's data. `check_program` has matched its kind.
fn check_data(
    group: &InstanceGroup,
    program: &GameMaterialProgram,
    blocks: &GroupBlocks,
) -> Result<(), GameProgramError> {
    let records = match &group.data {
        GroupData::Records(records) => records,
        GroupData::Uniform { semantic, prefix } => {
            return blocks.block_of(group, semantic, prefix).map(|_| ());
        }
    };
    let InstanceStreams::Records(stream) = &program.streams else {
        return Ok(());
    };
    let Some(expected) = usize::try_from(group.count)
        .ok()
        .and_then(|count| count.checked_mul(usize::try_from(stream.stride).ok()?))
    else {
        return Err(GameProgramError::GroupRecordSizeOverflow { group: group.id });
    };
    if expected != records.len() {
        return Err(GameProgramError::GroupRecordLength {
            group: group.id,
            expected,
            actual: records.len(),
        });
    }
    Ok(())
}

fn group_record_arc(group: &InstanceGroup) -> Arc<[u8]> {
    match &group.data {
        GroupData::Records(records) => records.clone(),
        GroupData::Uniform { prefix, .. } => prefix.clone(),
    }
}

fn check_bounds(group: &InstanceGroup) -> Result<(), GameProgramError> {
    let [min, max] = group.bounds;
    if !min.is_finite() || !max.is_finite() || min.cmpgt(max).any() {
        return Err(GameProgramError::GroupBounds { group: group.id });
    }
    Ok(())
}

/// Checks every retained group that selects `mesh` against its proposed geometry.
pub(super) fn validate_replacement(
    programs: &GameMaterialPrograms,
    mesh: usize,
    geometry: &GroupGeometry,
) -> Result<(), GameProgramError> {
    for group in programs
        .groups()
        .iter()
        .filter(|group| group.draw.mesh == mesh)
    {
        check_level(group, geometry)?;
    }
    Ok(())
}

/// Refuses a replacement that turns any level of a placed mesh into a format only groups draw.
pub(super) fn refuse_replacement_placements(
    programs: &GameMaterialPrograms,
    mesh: usize,
    geometry: &GroupGeometry,
) -> Result<(), GameProgramError> {
    if !geometry.placed.contains(&mesh) {
        return Ok(());
    }
    for (&(format, _choice), program) in programs.iter() {
        if !program.streams.groups_only() {
            continue;
        }
        if geometry
            .levels
            .get(mesh)
            .is_some_and(|levels| levels.iter().any(|level| level.format == Some(format)))
        {
            return Err(GameProgramError::RecordsPlacement { format, mesh });
        }
    }
    Ok(())
}

pub(super) fn refuse_records_placements(
    programs: &GameMaterialPrograms,
    geometry: &GroupGeometry,
) -> Result<(), GameProgramError> {
    for (&(format, _choice), program) in programs.iter() {
        if !program.streams.groups_only() {
            continue;
        }
        let drawn = geometry.placed.iter().copied().find(|&mesh| {
            geometry
                .levels
                .get(mesh)
                .is_some_and(|levels| levels.iter().any(|level| level.format == Some(format)))
        });
        if let Some(mesh) = drawn {
            return Err(GameProgramError::RecordsPlacement { format, mesh });
        }
    }
    Ok(())
}

impl crate::object::prepared::PreparedObjects {
    /// Refuses a group update while a frame source owns the active groups.
    pub(super) fn refuse_sourced_updates(
        &self,
        updates: &[GameMaterialInputUpdate],
    ) -> Result<(), GameProgramError> {
        if !self.registered_groups().sourced {
            return Ok(());
        }
        let group = updates.iter().find_map(|update| match update {
            GameMaterialInputUpdate::GroupRecords { group, .. }
            | GameMaterialInputUpdate::SelectDraw { group, .. } => Some(*group),
            GameMaterialInputUpdate::FrameConstants { .. }
            | GameMaterialInputUpdate::InstanceRecords { .. } => None,
        });
        group.map_or(Ok(()), |group| {
            Err(GameProgramError::SourcedGroupUpdate { group })
        })
    }

    /// The groups that `updates` change, as they are after the whole batch. Nothing changes here.
    pub(crate) fn updated_groups(
        &self,
        format: u16,
        updates: &[GameMaterialInputUpdate],
        programs: &GameMaterialPrograms,
    ) -> Result<Vec<InstanceGroup>, GameProgramError> {
        self.refuse_sourced_updates(updates)?;
        let mut changed: Vec<InstanceGroup> = Vec::new();
        for update in updates {
            let (GameMaterialInputUpdate::GroupRecords { group: id, .. }
            | GameMaterialInputUpdate::SelectDraw { group: id, .. }) = update
            else {
                continue;
            };
            let at = if let Some(at) = changed.iter().position(|group| group.id == *id) {
                at
            } else {
                changed.push(self.registered_group(*id, format)?);
                changed.len() - 1
            };
            self.update_group(&mut changed[at], update, programs)?;
        }
        Ok(changed)
    }

    fn registered_group(&self, id: u64, format: u16) -> Result<InstanceGroup, GameProgramError> {
        let active = self.registered_groups();
        let group = active
            .groups
            .iter()
            .find(|prepared| prepared.group.id == id)
            .map(|prepared| prepared.group.clone())
            .ok_or(GameProgramError::UnknownGroup { group: id })?;
        if group.format != format {
            return Err(GameProgramError::GroupFormat {
                group: id,
                registered: group.format,
                format,
            });
        }
        Ok(group)
    }

    fn update_group(
        &self,
        group: &mut InstanceGroup,
        update: &GameMaterialInputUpdate,
        programs: &GameMaterialPrograms,
    ) -> Result<(), GameProgramError> {
        let program = programs.get_choice(group.format, group.choice).ok_or(
            GameProgramError::GroupWithoutChoice {
                group: group.id,
                format: group.format,
                choice: group.choice,
            },
        )?;
        match update {
            GameMaterialInputUpdate::GroupRecords { bytes, .. } => {
                group.data = GroupData::Records(bytes.clone());
                check_program(group, program)?;
                check_data(group, program, &self.declared.group_blocks)
            }
            GameMaterialInputUpdate::SelectDraw { draw, .. } => {
                group.draw = draw.clone();
                let geometry = &self.declared.group_geometry;
                check_material(group, program, geometry.materials)?;
                check_level(group, geometry)?;
                super::group_checks::validate_unpack(group, self.declared.unpack.as_ref())
            }
            GameMaterialInputUpdate::FrameConstants { .. }
            | GameMaterialInputUpdate::InstanceRecords { .. } => Ok(()),
        }
    }

    /// The owner that keeps the buffers of `groups` alive for the frames that draw them.
    fn group_owner(
        &self,
        groups: &[Arc<PreparedGroup>],
    ) -> worldrunner_render_gpu::submission::FrameOwner<Vec<PreparedGroupRecords>> {
        let entries = groups.iter().map(|group| group.records.clone()).collect();
        worldrunner_render_gpu::submission::FrameOwner::new(entries, self.authority())
    }

    /// Installs groups that `updated_groups` returned. The next frame draws them.
    pub(crate) fn accept_groups(&mut self, changed: Vec<InstanceGroup>) {
        if changed.is_empty() {
            return;
        }
        let current = self.registered_groups();
        let mut groups = current.groups.clone();
        for group in changed {
            if let Some(prepared) = groups.iter_mut().find(|held| held.group.id == group.id) {
                Arc::make_mut(prepared).group = group;
            }
        }
        let owner = current.owner.as_ref().map(|_| self.group_owner(&groups));
        *self.declared.active.write() = Arc::new(super::ActiveGroups {
            groups,
            sourced: current.sourced,
            owner,
        });
    }

    /// Validates and replaces the selected group list as one update.
    pub(crate) fn install_selected_groups(
        &self,
        programs: &GameMaterialPrograms,
        groups: &[InstanceGroup],
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
    ) -> Result<(), GameProgramError> {
        let blocks = &self.declared.group_blocks;
        super::groups::validate_list(groups, programs, blocks, &self.declared.group_geometry)?;
        super::group_checks::validate_group_unpack(groups, self.declared.unpack.as_ref())?;
        let previous = self.registered_groups();
        let old_by_id: BTreeMap<_, _> = previous
            .groups
            .iter()
            .map(|prepared| (prepared.group.id, prepared))
            .collect();
        let pool = &self.declared.block_pool;
        let groups = groups
            .iter()
            .map(|group| match old_by_id.get(&group.id) {
                Some(old) if old.still_holds(group) => Ok(Arc::clone(old)),
                _ => prepare_group(group, blocks, pool, device, census).map(Arc::new),
            })
            .collect::<Result<Vec<_>, GameProgramError>>()?;
        if previous.sourced && same_prepared(&previous.groups, &groups) {
            return Ok(());
        }
        let owner = (!groups.is_empty()).then(|| self.group_owner(&groups));
        if !previous.sourced {
            *self.declared.registered.write() = Some(previous);
        }
        *self.declared.active.write() = Arc::new(super::ActiveGroups {
            groups,
            sourced: true,
            owner,
        });
        Ok(())
    }

    /// Restores the registered groups after the selected source stops owning the active list.
    pub(crate) fn restore_registered_groups(&self) {
        let active = self.registered_groups();
        if !active.sourced {
            return;
        }
        if let Some(registered) = self.declared.registered.write().take() {
            *self.declared.active.write() = registered;
        }
    }

    /// Uploads the records that no submitted frame has uploaded yet. A cancelled frame leaves
    /// them owed.
    pub(super) fn stage_group_records(
        &self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
    ) {
        let active = self.registered_groups();
        if active.sourced {
            return;
        }
        for prepared in &active.groups {
            let (PreparedGroupRecords::Resident(buffer), GroupData::Records(records)) =
                (&prepared.records, &prepared.group.data)
            else {
                continue;
            };
            let records = records.clone();
            if Arc::ptr_eq(&prepared.uploaded.read(), &records) {
                continue;
            }
            context.upload_buffer(buffer, 0, &records);
            let uploaded = prepared.uploaded.clone();
            crate::compositor::publication::stage(context, &prepared.uploaded, move || {
                *uploaded.write() = records;
            });
        }
    }

    /// The keys of everything `stage_declared_inputs` can publish, whichever groups are selected.
    pub(crate) fn group_write_keys(
        &self,
    ) -> Vec<worldrunner_render_gpu::submission::capture::WriteKey> {
        let mut keys = vec![crate::compositor::publication::key(
            &self.declared.block_pool,
        )];
        keys.extend(self.constant_write_keys());
        let active = self.registered_groups();
        if active.sourced {
            return keys;
        }
        let records = active
            .groups
            .iter()
            .filter(|prepared| matches!(prepared.group.data, GroupData::Records(_)))
            .map(|prepared| crate::compositor::publication::key(&prepared.uploaded));
        keys.extend(records);
        keys
    }
}
