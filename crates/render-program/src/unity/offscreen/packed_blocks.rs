//! CPU-only retained uniform blocks. Placement, limits and uploads belong to the current frame.

use std::collections::HashMap;
use std::sync::Arc;

use crate::properties::{PropertySet, PropertyValue, lookup, same_reading};
use crate::stats::Counters;
use crate::unity::buffers::BufferLayout;
use crate::unity::constants::{ConstantError, PackedConstants, pack_layout};

use super::build_metrics::BuildMetrics;
use super::plan::ProgramEntry;

#[derive(Default)]
pub(super) struct PackedBlocks {
    blocks: HashMap<(u32, u32), Block>,
}

struct Block {
    entry: Arc<ProgramEntry>,
    index: usize,
    min_len: usize,
    sources: Vec<Option<PropertyValue>>,
    packed: PackedConstants,
}

impl PackedBlocks {
    pub(super) fn get(
        &mut self,
        entry: &Arc<ProgramEntry>,
        index: usize,
        min_len: usize,
        layers: &[&PropertySet],
        counters: &Counters,
        metrics: Option<&BuildMetrics>,
    ) -> Result<&PackedConstants, ConstantError> {
        let target = &entry.constants[index];
        let key = (target.set, target.binding);
        let block = self.blocks.entry(key);
        if let std::collections::hash_map::Entry::Occupied(block) = block {
            if block.get().matches(entry, index, min_len, layers) {
                counters.blocks_reused();
                return Ok(&block.into_mut().packed);
            }
            let block = block.into_mut();
            *block = Block::pack(entry, index, min_len, layers, counters, metrics)?;
            return Ok(&block.packed);
        }
        Ok(&block
            .insert_entry(Block::pack(
                entry, index, min_len, layers, counters, metrics,
            )?)
            .into_mut()
            .packed)
    }
}

impl Block {
    fn matches(
        &self,
        entry: &Arc<ProgramEntry>,
        index: usize,
        min_len: usize,
        layers: &[&PropertySet],
    ) -> bool {
        let buffer = &entry.constants[index].buffer;
        // The program entry is immutable and replaced on shader registration. If selection
        // switched programs, still reuse a block with an identical layout and binding size.
        self.min_len == min_len
            && ((Arc::ptr_eq(entry, &self.entry) && index == self.index)
                || *buffer == self.entry.constants[self.index].buffer)
            && readings(buffer, layers)
                .zip(&self.sources)
                .all(|(current, retained)| same_reading(current, retained.as_ref()))
    }

    fn pack(
        entry: &Arc<ProgramEntry>,
        index: usize,
        min_len: usize,
        layers: &[&PropertySet],
        counters: &Counters,
        metrics: Option<&BuildMetrics>,
    ) -> Result<Self, ConstantError> {
        let buffer = &entry.constants[index].buffer;
        counters.blocks_packed();
        let packed = pack_layout(buffer, &[], layers, min_len)?;
        if let Some(metrics) = metrics {
            metrics
                .uniform_blocks_packed
                .set(metrics.uniform_blocks_packed.get() + 1);
            metrics
                .bytes_packed
                .set(metrics.bytes_packed.get() + packed.bytes.len());
        }
        let sources = readings(buffer, layers)
            .map(Option::<&PropertyValue>::cloned)
            .collect();
        Ok(Self {
            entry: entry.clone(),
            index,
            min_len,
            sources,
            packed,
        })
    }
}

/// The first value of each member (including struct members), before the packer's numeric
/// coercions. A shadowed value cannot affect the packed bytes or missing member report.
fn readings<'a>(
    buffer: &'a BufferLayout,
    layers: &'a [&PropertySet],
) -> impl Iterator<Item = Option<&'a PropertyValue>> {
    buffer
        .members
        .iter()
        .chain(buffer.structs.iter().flat_map(|s| &s.members))
        .map(|member| {
            member
                .name
                .resolve(&[])
                .ok()
                .and_then(|name| lookup(layers, name))
        })
}
