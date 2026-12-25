//! The instances of a batch draw: a window of a raw buffer a game's shader reads per instance,
//! the game's metadata words and the indexes of the instances to draw.
use super::properties::check_name;
use super::{ComputeBufferId, GraphicsError, MAX_PROPERTIES_PER_KIND};
use crate::{World, WorldError};
use std::sync::Arc;

/// Most instance indexes one batch draw lists.
pub const MAX_BATCH_VISIBLE: usize = 1 << 20;

/// Most pass tags one batch draw names.
pub const MAX_BATCH_PASS_TAGS: usize = 8;

/// What a batch draw makes instances of: `size` bytes of `buffer` from `offset`, which the shader
/// reads as its instance data. The world and the ABI do not read the bytes or know their layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawBatch {
    pub buffer: ComputeBufferId,
    pub offset: u64,
    pub size: u64,
    /// The metadata word of each per-instance property the game set, by the property's name. The
    /// host copies a word into the shader's metadata member of that name as it is. Calls that
    /// repeat a list share it.
    pub metadata: Arc<[(String, u32)]>,
    /// The index of each instance to draw, in the order they draw. An empty list draws nothing
    /// and keeps the record's place among the frame's records.
    pub visible: Vec<u32>,
    /// The `LightMode` values of the passes the draw is for, in order of preference, as a
    /// renderer list names them. A draw with tags draws the pass of the first tag any pass of the
    /// material's shader has, and is skipped when no pass has one. A draw without tags uses the
    /// record's pass.
    pub pass_tags: Arc<[String]>,
    /// The ordinary layer from the draw range's filter settings.
    pub layer: u32,
    /// The frame-local renderer list that owns this draw, or zero for an explicit batch draw.
    pub list: u64,
    /// The culling splits where the command's instances are visible.
    pub split_visibility_mask: u32,
    /// Batch draw command flags. The host preserves these bits; rendering support is per flag.
    pub flags: u32,
}

impl World {
    /// Checks a batch: its buffer is live, its window is not empty and lies inside the buffer,
    /// its metadata names are property names, its pass tags are names, and its lists are within their limits.
    pub(super) fn check_batch(&self, batch: &DrawBatch) -> Result<(), WorldError> {
        if batch.layer >= u32::BITS
            || (batch.list != 0 && !self.graphics.lists.contains(&batch.list))
        {
            return Err(GraphicsError::InvalidOffscreen.into());
        }
        let held = self.compute_buffer(batch.buffer)?;
        let end = batch
            .offset
            .checked_add(batch.size)
            .filter(|&end| batch.size > 0 && end <= held.contents.len() as u64);
        if end.is_none() {
            return Err(GraphicsError::ComputeRange.into());
        }
        if batch.metadata.len() > MAX_PROPERTIES_PER_KIND
            || batch.visible.len() > MAX_BATCH_VISIBLE
            || batch.pass_tags.len() > MAX_BATCH_PASS_TAGS
        {
            return Err(GraphicsError::InvalidOffscreen.into());
        }
        for name in batch
            .metadata
            .iter()
            .map(|(name, _)| name)
            .chain(batch.pass_tags.iter())
        {
            check_name(name)?;
        }
        Ok(())
    }
}

/// Bytes of the five 32-bit words of an indexed draw's args.
pub const INDIRECT_ARGS_BYTES: u64 = 20;

impl World {
    /// Checks that `buffer` is live and holds 20 bytes of draw args at `offset`, a multiple of 4.
    /// The words are never read: a kernel may write them on the GPU.
    pub(super) fn check_indirect_args(
        &self,
        buffer: ComputeBufferId,
        offset: u64,
    ) -> Result<(), WorldError> {
        let held = self.compute_buffer(buffer)?;
        let fits = offset
            .checked_add(INDIRECT_ARGS_BYTES)
            .is_some_and(|end| end <= held.contents.len() as u64);
        if offset.is_multiple_of(4) && fits {
            Ok(())
        } else {
            Err(GraphicsError::ComputeRange.into())
        }
    }
}
