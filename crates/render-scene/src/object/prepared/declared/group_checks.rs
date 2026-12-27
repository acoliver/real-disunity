use super::GameProgramError;
use super::validation::{stream_layout_error, validate_device_layout, validate_stage_inputs};
use crate::object::declared_layout::declared_layout;
use crate::object::{GameMaterialProgram, GameMaterialPrograms};
use worldrunner_render_plan::DeclaredVertexFormat;
use worldrunner_render_program::runtime::VertexLayoutSpec;

/// Checks the groups against the resident geometry of `declared` and uploads the group data.
/// Every check runs before the first allocation.
pub(super) fn prepare_candidate(
    programs: &GameMaterialPrograms,
    blocks: &super::uniform::GroupBlocks,
    pool: &std::sync::Arc<super::pool::BlockPool>,
    declared: &super::Declared,
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
) -> Result<Vec<super::groups::PreparedGroup>, GameProgramError> {
    let groups = programs.groups();
    super::groups::validate_list(groups, programs, blocks, &declared.group_geometry)?;
    validate_group_unpack(groups, declared.unpack.as_ref())?;
    super::groups::prepare_list(groups, blocks, pool, device, census)
}

pub(super) fn validate_programs(
    programs: &GameMaterialPrograms,
    formats: &[DeclaredVertexFormat],
    device: &wgpu::Device,
) -> Result<(), GameProgramError> {
    for (&(id, _choice), program) in programs.iter() {
        super::inputs::validate_frame_constant_blocks(id, program)?;
        let format = formats
            .get(usize::from(id))
            .ok_or(GameProgramError::UnknownFormat(id))?;
        let mut view = format.clone();
        if let Some(attributes) = &program.vertex_attributes {
            view.attributes.clone_from(attributes);
        }
        let layout = declared_layout(&view, &program.streams)
            .map_err(|fault| stream_layout_error(id, program, fault))?;
        validate_device_layout(id, program, &layout, &device.limits())?;
        validate_selected_stages(id, program, &layout)?;
        refuse_undrawable_streams(id, program)?;
    }
    Ok(())
}

pub(super) fn validate_group_unpack(
    groups: &[crate::object::InstanceGroup],
    unpack: Option<&super::DeclaredUnpack>,
) -> Result<(), GameProgramError> {
    for group in groups {
        validate_unpack(group, unpack)?;
    }
    Ok(())
}

pub(super) fn validate_unpack(
    group: &crate::object::InstanceGroup,
    unpack: Option<&super::DeclaredUnpack>,
) -> Result<(), GameProgramError> {
    if group.count > 0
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
        crate::object::InstanceStreams::Engine
            | crate::object::InstanceStreams::Records(_)
            | crate::object::InstanceStreams::VertexOnly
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
