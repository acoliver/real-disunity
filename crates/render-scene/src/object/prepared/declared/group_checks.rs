use super::GameProgramError;
use super::validation::{stream_layout_error, validate_device_layout, validate_stage_inputs};
use crate::object::declared_layout::declared_layout;
use crate::object::{GameMaterialProgram, GameMaterialPrograms};
use worldrunner_render_plan::DeclaredVertexFormat;
use worldrunner_render_program::runtime::VertexLayoutSpec;

/// Checks the groups and the placements against `geometry` and uploads the group records.
/// Every check runs before the first allocation.
pub(super) fn prepare_candidate(
    programs: &GameMaterialPrograms,
    geometry: &super::groups::GroupGeometry,
    unpack: Option<&super::DeclaredUnpack>,
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) -> Result<Vec<super::groups::PreparedGroup>, GameProgramError> {
    super::groups::refuse_records_placements(programs, geometry)?;
    super::groups::validate(programs, geometry)?;
    validate_group_unpack(programs, unpack)?;
    super::groups::prepare(programs, device, census)
}

pub(super) fn validate_programs(
    programs: &GameMaterialPrograms,
    formats: &[DeclaredVertexFormat],
    device: &wgpu::Device,
) -> Result<(), GameProgramError> {
    for (&id, program) in programs.iter() {
        super::inputs::validate_frame_constant_blocks(id, program)?;
        let format = formats
            .get(usize::from(id))
            .ok_or(GameProgramError::UnknownFormat(id))?;
        let layout = declared_layout(format, &program.streams)
            .map_err(|fault| stream_layout_error(id, program, fault))?;
        validate_device_layout(id, program, &layout, &device.limits())?;
        validate_selected_stages(id, program, &layout)?;
        refuse_undrawable_streams(id, program)?;
    }
    Ok(())
}

pub(super) fn validate_group_unpack(
    programs: &GameMaterialPrograms,
    unpack: Option<&super::DeclaredUnpack>,
) -> Result<(), GameProgramError> {
    for group in programs.groups() {
        let program = programs
            .get(group.format)
            .ok_or(GameProgramError::GroupWithoutProgram(group.format))?;
        validate_unpack(group, program, unpack)?;
    }
    Ok(())
}

pub(super) fn validate_unpack(
    group: &crate::object::InstanceGroup,
    program: &GameMaterialProgram,
    unpack: Option<&super::DeclaredUnpack>,
) -> Result<(), GameProgramError> {
    if super::install::program_reads_set_three(group.format, program)?
        && unpack
            .and_then(|data| data.slot(group.draw.mesh, group.draw.level))
            .is_none()
    {
        return Err(GameProgramError::GroupUnpackMissing { group: group.id });
    }
    Ok(())
}

fn validate_selected_stages(
    id: u16,
    program: &GameMaterialProgram,
    layout: &VertexLayoutSpec,
) -> Result<(), GameProgramError> {
    validate_stage_inputs(id, None, &program.stages.vertex, layout)?;
    for (&slot, stages) in &program.slot_variants {
        validate_stage_inputs(id, Some(slot), &stages.vertex, layout)?;
    }
    Ok(())
}

fn refuse_undrawable_streams(
    id: u16,
    program: &GameMaterialProgram,
) -> Result<(), GameProgramError> {
    if matches!(
        program.streams,
        crate::object::InstanceStreams::Engine | crate::object::InstanceStreams::Records(_)
    ) {
        return Ok(());
    }
    Err(GameProgramError::StreamLayout {
        format: id,
        slot: None,
        entry_point: program.stages.vertex.entry_point.clone(),
        field: "instance streams".into(),
        reason: "record streams are validated but not drawable in this slice".into(),
    })
}
