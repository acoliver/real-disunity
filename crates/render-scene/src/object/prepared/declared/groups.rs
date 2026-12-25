use std::collections::BTreeSet;
use std::sync::Arc;

use super::GameProgramError;
use crate::object::{
    GameMaterialInputUpdate, GameMaterialProgram, GameMaterialPrograms, InstanceGroup,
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

pub(crate) enum PreparedGroupRecords {
    Empty,
    Resident(worldrunner_render_gpu::census::Tracked<wgpu::Buffer>),
}

pub(crate) struct PreparedGroup {
    pub(crate) group: InstanceGroup,
    pub(crate) records: PreparedGroupRecords,
    /// The record bytes that the last submitted frame left in the buffer.
    uploaded: Arc<parking_lot::RwLock<Arc<[u8]>>>,
}

pub(super) fn validate(
    programs: &GameMaterialPrograms,
    geometry: &GroupGeometry,
) -> Result<(), GameProgramError> {
    for group in programs.groups() {
        check_group(group, programs, geometry)?;
    }
    Ok(())
}

pub(super) fn prepare(
    programs: &GameMaterialPrograms,
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) -> Result<Vec<PreparedGroup>, GameProgramError> {
    programs
        .groups()
        .iter()
        .map(|group| {
            let records = if group.count == 0 {
                PreparedGroupRecords::Empty
            } else {
                PreparedGroupRecords::Resident(census.create_buffer_init(
                    device,
                    "declared instance group records",
                    worldrunner_render_gpu::census::ResourceClass::Instance,
                    &wgpu::util::BufferInitDescriptor {
                        label: Some("declared instance group records"),
                        contents: &group.records,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    },
                )?)
            };
            Ok(PreparedGroup {
                group: group.clone(),
                records,
                uploaded: Arc::new(parking_lot::RwLock::new(group.records.clone())),
            })
        })
        .collect()
}

fn check_group(
    group: &InstanceGroup,
    programs: &GameMaterialPrograms,
    geometry: &GroupGeometry,
) -> Result<(), GameProgramError> {
    let program = programs
        .get(group.format)
        .ok_or(GameProgramError::GroupWithoutProgram(group.format))?;
    check_program(group, program)?;
    check_material(group, program, geometry.materials)?;
    check_level(group, geometry)?;
    check_records(group, program)?;
    check_bounds(group)
}

fn check_program(
    group: &InstanceGroup,
    program: &GameMaterialProgram,
) -> Result<(), GameProgramError> {
    if !matches!(program.streams, InstanceStreams::Records(_)) {
        return Err(GameProgramError::GroupProgramStreams {
            format: group.format,
        });
    }
    Ok(())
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
    if !program.material_layout.bindings.is_empty()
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

fn check_records(
    group: &InstanceGroup,
    program: &GameMaterialProgram,
) -> Result<(), GameProgramError> {
    let InstanceStreams::Records(stream) = &program.streams else {
        return Ok(());
    };
    let Some(expected) = usize::try_from(group.count)
        .ok()
        .and_then(|count| count.checked_mul(usize::try_from(stream.stride).ok()?))
    else {
        return Err(GameProgramError::GroupRecordSizeOverflow { group: group.id });
    };
    if expected != group.records.len() {
        return Err(GameProgramError::GroupRecordLength {
            group: group.id,
            expected,
            actual: group.records.len(),
        });
    }
    Ok(())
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

/// Refuses a replacement that turns any level of a placed mesh into a records format.
pub(super) fn refuse_replacement_placements(
    programs: &GameMaterialPrograms,
    mesh: usize,
    geometry: &GroupGeometry,
) -> Result<(), GameProgramError> {
    if !geometry.placed.contains(&mesh) {
        return Ok(());
    }
    for (&format, program) in programs.iter() {
        if !matches!(program.streams, InstanceStreams::Records(_)) {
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
    for (&format, program) in programs.iter() {
        if !matches!(program.streams, InstanceStreams::Records(_)) {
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
    /// The groups that `updates` change, as they are after the whole batch. Nothing changes here.
    pub(crate) fn updated_groups(
        &self,
        format: u16,
        updates: &[GameMaterialInputUpdate],
        programs: &GameMaterialPrograms,
    ) -> Result<Vec<InstanceGroup>, GameProgramError> {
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
                changed.push(self.registered_group(*id, format)?.clone());
                changed.len() - 1
            };
            self.update_group(&mut changed[at], update, programs)?;
        }
        Ok(changed)
    }

    fn registered_group(&self, id: u64, format: u16) -> Result<&InstanceGroup, GameProgramError> {
        let group = self
            .declared
            .groups
            .iter()
            .map(|prepared| &prepared.group)
            .find(|group| group.id == id)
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
        let program = programs
            .get(group.format)
            .ok_or(GameProgramError::GroupWithoutProgram(group.format))?;
        match update {
            GameMaterialInputUpdate::GroupRecords { bytes, .. } => {
                group.records = bytes.clone();
                check_records(group, program)
            }
            GameMaterialInputUpdate::SelectDraw { draw, .. } => {
                group.draw = draw.clone();
                let geometry = &self.declared.group_geometry;
                check_material(group, program, geometry.materials)?;
                check_level(group, geometry)?;
                super::group_checks::validate_unpack(group, program, self.declared.unpack.as_ref())
            }
            GameMaterialInputUpdate::FrameConstants { .. }
            | GameMaterialInputUpdate::InstanceRecords { .. } => Ok(()),
        }
    }

    /// Installs groups that `updated_groups` returned. The next frame draws them.
    pub(crate) fn accept_groups(&mut self, changed: Vec<InstanceGroup>) {
        for group in changed {
            let held = &mut self.declared.groups;
            if let Some(prepared) = held.iter_mut().find(|held| held.group.id == group.id) {
                prepared.group = group;
            }
        }
    }

    /// Uploads the records that no submitted frame has uploaded yet. A cancelled frame leaves
    /// them owed.
    pub(crate) fn stage_group_records(
        &self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
    ) {
        for prepared in &self.declared.groups {
            let PreparedGroupRecords::Resident(buffer) = &prepared.records else {
                continue;
            };
            let records = prepared.group.records.clone();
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

    pub(crate) fn group_write_keys(
        &self,
    ) -> impl Iterator<Item = worldrunner_render_gpu::submission::capture::WriteKey> + '_ {
        self.declared
            .groups
            .iter()
            .map(|prepared| crate::compositor::publication::key(&prepared.uploaded))
    }
}
