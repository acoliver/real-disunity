use super::super::PreparedObjects;
use super::{FrameConstants, GameProgramError};
use crate::object::{GameMaterialInputUpdate, GameMaterialProgram};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) fn validate_frame_constant_blocks(
    format: u16,
    program: &GameMaterialProgram,
) -> Result<(), GameProgramError> {
    let mut seen = std::collections::BTreeSet::new();
    for block in &program.frame_constants {
        if !seen.insert(block.index) {
            return Err(GameProgramError::DuplicateFrameConstantBlock {
                format,
                block: block.index,
            });
        }
    }
    Ok(())
}

pub(super) fn frame_constant_layout(
    program: &GameMaterialProgram,
    alignment: u64,
) -> (BTreeMap<u32, (u64, u64)>, u64) {
    let mut blocks = BTreeMap::new();
    let mut size = 0_u64;
    for block in &program.frame_constants {
        let offset = size.next_multiple_of(alignment);
        blocks.insert(block.index, (offset, u64::from(block.bytes)));
        size = offset + u64::from(block.bytes);
    }
    (blocks, size)
}

/// One byte range of a backing, checked against its owner before any write is staged.
pub(super) struct StagedWrite<'a> {
    pub(super) buffer: &'a wgpu::Buffer,
    pub(super) offset: u64,
    pub(super) bytes: &'a Arc<[u8]>,
    /// The frame-constant block the range covers.
    pub(super) constants: Option<(&'a FrameConstants, u32)>,
}

/// The zeroed frame-constant backing of `program`, or `None` when it declares no blocks.
///
/// Blocks are packed in declaration order, each at the device's uniform-buffer alignment.
/// The backing is census-tracked under the uniform class and the same write lane as every
/// other declared backing, so an update lands before the next dependent draw.
pub(super) fn frame_constants_buffer(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    program: &GameMaterialProgram,
) -> Result<Option<FrameConstants>, GameProgramError> {
    if program.frame_constants.is_empty() {
        return Ok(None);
    }
    let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
    let (blocks, size) = frame_constant_layout(program, alignment);
    let buffer = census.create_buffer(
        device,
        "declared frame constants",
        worldrunner_render_gpu::census::ResourceClass::Uniform,
        &wgpu::BufferDescriptor {
            label: Some("declared frame constants"),
            size,
            usage: wgpu::BufferUsages::UNIFORM
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        },
    )?;
    Ok(Some(FrameConstants::new(buffer, blocks)))
}

impl PreparedObjects {
    /// Applies `updates` to the installed declared program of `format_id`, writing each
    /// checked range through the submission lane ahead of the next dependent draw.
    ///
    /// Every update is validated before any byte is staged, so a refused batch changes
    /// nothing. Updates never re-register the program, rebuild pipelines or re-upload
    /// instance data.
    ///
    /// Frame constants belong to the registered groups. While a frame source owns the active
    /// groups they are kept, and written once the source is left.
    ///
    /// # Errors
    /// [`GameProgramError`] for a format with no installed program, an unknown frame-constant
    /// block, a size-mismatched or out-of-range update; nothing is written then.
    pub(crate) fn update_game_material_inputs(
        &self,
        format_id: u16,
        updates: &[GameMaterialInputUpdate],
    ) -> Result<(), GameProgramError> {
        if !self
            .declared
            .materials
            .keys()
            .any(|(format, _)| *format == format_id)
        {
            return Err(GameProgramError::NoProgram(format_id));
        }
        self.refuse_sourced_updates(updates)?;
        if updates.iter().all(|update| {
            matches!(
                update,
                GameMaterialInputUpdate::GroupRecords { .. }
                    | GameMaterialInputUpdate::SelectDraw { .. }
            )
        }) {
            return Ok(());
        }
        let Some(material) = self.declared.materials.get(&(format_id, 0)) else {
            return Err(GameProgramError::NoProgram(format_id));
        };
        let mut staged = Vec::with_capacity(updates.len());
        for update in updates {
            staged.extend(update_validation::validate_update(
                format_id, material, update,
            )?);
        }
        let sourced = self.registered_groups().sourced;
        for write in staged {
            if let Some((constants, block)) = write.constants {
                constants.sent.write().insert(block, write.bytes.clone());
                if sourced {
                    continue;
                }
                let mut submitted = constants.submitted.write();
                submitted.insert(block, write.bytes.clone());
            }
            self.authority
                .write_buffer(write.buffer, write.offset, write.bytes);
        }
        Ok(())
    }
}

mod update_validation;
