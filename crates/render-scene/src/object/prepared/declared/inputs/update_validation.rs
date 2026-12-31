use super::super::constants::check_block;
use super::super::error::ConstantsFault;
use super::super::{DeclaredMaterial, GameProgramError};
use super::StagedWrite;
use crate::object::GameMaterialInputUpdate;
use std::sync::Arc;

/// Checks one `update` against the installed backing of `format_id` and names its write.
pub(super) fn validate_update<'a>(
    format_id: u16,
    material: &'a DeclaredMaterial,
    update: &'a GameMaterialInputUpdate,
) -> Result<Option<StagedWrite<'a>>, GameProgramError> {
    match update {
        GameMaterialInputUpdate::FrameConstants { block, bytes } => {
            validate_frame_constants(format_id, material, *block, bytes).map(Some)
        }
        GameMaterialInputUpdate::InstanceRecords {
            first,
            count,
            bytes,
        } => validate_instance_records(format_id, material, *first, *count, bytes).map(Some),
        GameMaterialInputUpdate::GroupRecords { .. }
        | GameMaterialInputUpdate::SelectDraw { .. } => Ok(None),
    }
}

fn validate_frame_constants<'a>(
    format: u16,
    material: &'a DeclaredMaterial,
    block: u32,
    bytes: &'a Arc<[u8]>,
) -> Result<StagedWrite<'a>, GameProgramError> {
    let unknown = GameProgramError::UnknownFrameConstantBlock { format, block };
    let Some(constants) = &material.frame_constants else {
        return Err(unknown);
    };
    check_block(&material.program, block, bytes).map_err(|fault| match fault {
        ConstantsFault::Undeclared | ConstantsFault::Missing => unknown,
        ConstantsFault::Size { declared, got } => GameProgramError::FrameConstantSize {
            format,
            block,
            declared,
            got,
        },
        ConstantsFault::Unaligned { got } => {
            GameProgramError::FrameConstantAlignment { format, block, got }
        }
    })?;
    let (offset, _) = constants.blocks[&block];
    Ok(StagedWrite {
        buffer: &constants.buffer,
        offset,
        bytes,
        constants: Some((constants, block)),
    })
}

fn validate_instance_records<'a>(
    format_id: u16,
    material: &'a DeclaredMaterial,
    first: u32,
    count: u32,
    bytes: &'a Arc<[u8]>,
) -> Result<StagedWrite<'a>, GameProgramError> {
    let stride = material.program.instance_stride;
    let records = material.program.instance_count().unwrap_or(0);
    let last = first.saturating_add(count);
    if u64::from(last) > u64::try_from(records).unwrap_or(u64::MAX) {
        return Err(GameProgramError::InstanceRange {
            format: format_id,
            first,
            count,
            last,
            installed: records,
        });
    }
    let expected = (count as usize).checked_mul(stride as usize).unwrap_or(0);
    if bytes.len() != expected {
        return Err(GameProgramError::InstanceSize {
            format: format_id,
            first,
            count,
            last,
            stride,
            expected,
            got: bytes.len(),
        });
    }
    let Some(buffer) = material.instance_data.as_ref() else {
        return Err(GameProgramError::NoInstanceData(format_id));
    };
    Ok(StagedWrite {
        buffer,
        offset: u64::from(first) * u64::from(stride),
        bytes,
        constants: None,
    })
}
