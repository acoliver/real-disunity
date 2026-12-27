//! CPU-only retained uniform blocks. Placement, limits and uploads belong to the current frame.

use rustc_hash::FxHashMap;
use std::sync::Arc;

use crate::properties::{PropertySet, same_reading};
use crate::stats::Counters;
use crate::unity::buffers::BufferLayout;
use crate::unity::constants::{
    ConstantError, PackedConstants, neutral_layout, pack_neutral_layout,
};

use super::block_sources::{MemberKeys, Sources};
use super::build_metrics::BuildMetrics;
use super::constants_plan::{BlockIdentity, hash_bytes};
use super::plan::{BlockLayout, ProgramEntry};

#[derive(Clone, Copy)]
pub(super) struct BlockTarget<'a> {
    pub(super) entry: &'a Arc<ProgramEntry>,
    pub(super) index: usize,
    pub(super) min_len: usize,
}

pub(super) struct GlobalBlockRequest<'a> {
    pub(super) scope: GlobalScope<'a>,
    pub(super) draw: &'a mut PackedBlocks,
    pub(super) target: BlockTarget<'a>,
    pub(super) layers: &'a [&'a PropertySet],
    pub(super) counters: &'a Counters,
    pub(super) metrics: Option<&'a BuildMetrics>,
}

#[derive(Default)]
pub(super) struct PackedBlocks {
    blocks: FxHashMap<(u32, u32), Arc<Block>>,
}

/// The immutable global and view layers used by a draw in this build.
#[derive(Clone, Copy)]
pub(super) struct GlobalScope<'a> {
    pub(super) globals: &'a PropertySet,
    pub(super) view: Option<&'a PropertySet>,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct ScopeKey {
    globals: *const PropertySet,
    view: Option<*const PropertySet>,
}

/// Shared `PGlobals` blocks are local to a build. Layout ids cover identical layouts even when different
/// programs declare them; addresses identify immutable inputs only within this build.
#[derive(Default)]
pub(super) struct GlobalBlocks {
    layout_ids: FxHashMap<*const BufferLayout, usize>,
    layouts: Vec<BufferLayout>,
    blocks: FxHashMap<(ScopeKey, usize, usize), SharedReads>,
}

struct SharedReads {
    first: Arc<Block>,
    /// When the first draw has an override, the ordinary global/view reads can still share.
    base: Option<Arc<Block>>,
}

impl SharedReads {
    /// Whether a draw with `layers` reads every value from the global and view layers.
    fn reads_only_shared_layers(&self, scope: GlobalScope<'_>, layers: &[&PropertySet]) -> bool {
        let base = [scope.view.unwrap_or(scope.globals), scope.globals];
        let keys = self.first.sources.keys();
        keys.readings(layers)
            .zip(keys.readings(&base))
            .all(|(actual, base)| same_reading(actual, base))
    }
}

impl GlobalBlocks {
    fn layout_id(&mut self, layout: &BufferLayout) -> usize {
        *self
            .layout_ids
            .entry(std::ptr::from_ref(layout))
            .or_insert_with(|| {
                self.layouts
                    .iter()
                    .position(|held| held == layout)
                    .unwrap_or_else(|| {
                        self.layouts.push(layout.clone());
                        self.layouts.len() - 1
                    })
            })
    }

    pub(super) fn get(
        &mut self,
        request: GlobalBlockRequest<'_>,
    ) -> Result<Option<Arc<Block>>, ConstantError> {
        use std::collections::hash_map::Entry;

        let GlobalBlockRequest {
            scope,
            draw,
            target,
            layers,
            counters,
            metrics,
        } = request;
        let (entry, index) = (target.entry, target.index);
        let layout = &entry.constants[index].buffer;
        if !layout
            .name
            .resolve(&[])
            .is_ok_and(|name| name.starts_with("PGlobals"))
        {
            return Ok(None);
        }
        let key = ScopeKey {
            globals: std::ptr::from_ref(scope.globals),
            view: scope.view.map(std::ptr::from_ref),
        };
        let layout_id = self.layout_id(layout);
        let held = match self.blocks.entry((key, layout_id, target.min_len)) {
            Entry::Occupied(block) => block.into_mut(),
            Entry::Vacant(block) => {
                let first = draw.get(target, layers, counters, metrics)?;
                return Ok(Some(
                    block
                        .insert(SharedReads {
                            first: first.clone(),
                            base: None,
                        })
                        .first
                        .clone(),
                ));
            }
        };
        if held.first.matches_values(layers) {
            draw.remember(entry, index, &held.first);
            counters.blocks_reused();
            return Ok(Some(held.first.clone()));
        }
        if held.base.is_some() {
            let base = held
                .base
                .as_ref()
                .filter(|base| base.matches_values(layers));
            if let Some(base) = base {
                draw.remember(entry, index, base);
                counters.blocks_reused();
            }
            return Ok(base.cloned());
        }
        if !held.reads_only_shared_layers(scope, layers) {
            return Ok(None);
        }
        let base = draw.get(target, layers, counters, metrics)?;
        Ok(Some(held.base.insert(base.clone()).clone()))
    }
}

pub(super) struct Block {
    identity: Arc<()>,
    /// The hash of the packed bytes, which a reused block brings to every build that places it.
    hash: blake3::Hash,
    entry: Arc<ProgramEntry>,
    index: usize,
    min_len: usize,
    sources: Sources,
    pub(super) packed: PackedConstants,
}
impl PackedBlocks {
    pub(super) fn get(
        &mut self,
        target: BlockTarget<'_>,
        layers: &[&PropertySet],
        counters: &Counters,
        metrics: Option<&BuildMetrics>,
    ) -> Result<&Arc<Block>, ConstantError> {
        use std::collections::hash_map::Entry;

        let BlockTarget {
            entry,
            index,
            min_len,
        } = target;
        let target = &entry.constants[index];
        let block = match self.blocks.entry((target.set, target.binding)) {
            Entry::Occupied(held) => {
                let held = held.into_mut();
                if held.matches(entry, index, min_len, layers) {
                    counters.blocks_reused();
                } else {
                    *held = Arc::new(Block::pack(
                        entry, index, min_len, layers, counters, metrics,
                    )?);
                }
                held
            }
            Entry::Vacant(held) => held.insert(Arc::new(Block::pack(
                entry, index, min_len, layers, counters, metrics,
            )?)),
        };
        Ok(block)
    }

    /// Any sharer can seed the next build, even when a record changes draw order.
    fn remember(&mut self, entry: &ProgramEntry, index: usize, block: &Arc<Block>) {
        let target = &entry.constants[index];
        let held = self
            .blocks
            .entry((target.set, target.binding))
            .or_insert_with(|| block.clone());
        if !Arc::ptr_eq(held, block) {
            *held = block.clone();
        }
    }
}

impl BlockLayout {
    fn member_keys(&self, buffer: &BufferLayout) -> &Arc<MemberKeys> {
        self.keys.get_or_init(|| Arc::new(MemberKeys::new(buffer)))
    }

    fn neutral(
        &self,
        buffer: &BufferLayout,
        min_len: usize,
    ) -> Result<Arc<crate::constants::ConstantLayout>, ConstantError> {
        let held = self
            .neutral
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((held_min, layout)) = held.as_ref()
            && *held_min == min_len
        {
            return Ok(Arc::clone(layout));
        }
        drop(held);
        let layout = Arc::new(neutral_layout(buffer, &[], min_len)?);
        let mut held = self
            .neutral
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if held.is_none() {
            *held = Some((min_len, Arc::clone(&layout)));
        }
        Ok(layout)
    }
}

impl Block {
    pub(super) fn identity(&self) -> BlockIdentity {
        BlockIdentity {
            identity: self.identity.clone(),
            hash: self.hash,
        }
    }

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
            && self.matches_values(layers)
    }

    fn matches_values(&self, layers: &[&PropertySet]) -> bool {
        self.sources.matches(layers)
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
        let slot = &entry.block_layouts[index];
        let neutral = slot.neutral(buffer, min_len)?;
        let packed = pack_neutral_layout(&neutral, layers, min_len)?;
        if let Some(metrics) = metrics {
            metrics
                .uniform_blocks_packed
                .set(metrics.uniform_blocks_packed.get() + 1);
            metrics
                .bytes_packed
                .set(metrics.bytes_packed.get() + packed.bytes.len());
        }
        let keys = Arc::clone(slot.member_keys(buffer));
        let sources = Sources::capture_keys(keys, layers);
        Ok(Self {
            identity: Arc::new(()),
            hash: hash_bytes(&packed.bytes, metrics),
            entry: entry.clone(),
            index,
            min_len,
            sources,
            packed,
        })
    }
}

/// Each member's name (including struct members), or none for a member named by index.
pub(super) fn member_names(buffer: &BufferLayout) -> impl Iterator<Item = Option<&str>> {
    buffer
        .members
        .iter()
        .chain(buffer.structs.iter().flat_map(|s| &s.members))
        .map(|member| member.name.resolve(&[]).ok())
}

#[cfg(test)]
#[path = "packed_layout_hold_tests.rs"]
mod packed_layout_hold_tests;
