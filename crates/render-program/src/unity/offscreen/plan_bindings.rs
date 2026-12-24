//! Application of a selected program's bindings and constants to one draw.

use std::sync::Arc;

use crate::layout::Slot;

use super::build_metrics::BuildSpan;
use super::constant_sets::{DerivedSets, SetStack};
use super::error::OffscreenError;
use super::frame_draws::BindingRanges;
use super::packed_blocks::{Block, BlockTarget, GlobalBlockRequest, GlobalScope, PackedBlocks};
use super::plan::{BindingAction, DrawPlan, DrawSpec, PendingConstant, ProgramEntry, Services};
use super::sampling;
use super::selection::Selection;

#[derive(Clone, Copy)]
struct ConstantBinding<'a, 'b> {
    spec: &'a DrawSpec<'b>,
    entry: &'a Arc<ProgramEntry>,
    index: usize,
    slot: &'a Slot,
}

impl Services<'_> {
    /// Reuse retained binding descriptions when valid, otherwise build a complete new plan.
    pub(super) fn apply(
        &mut self,
        spec: &DrawSpec<'_>,
        chosen: &mut Selection,
        blocks: &mut PackedBlocks,
    ) -> Result<DrawPlan, OffscreenError> {
        if let Some(plan) = self.reuse_applied(spec, chosen, blocks)? {
            return Ok(plan);
        }
        self.apply_full(spec, chosen, blocks)
    }

    /// Build the frame-local bindings from scratch and check them against the current tracker.
    fn apply_full(
        &mut self,
        spec: &DrawSpec<'_>,
        chosen: &mut Selection,
        blocks: &mut PackedBlocks,
    ) -> Result<DrawPlan, OffscreenError> {
        self.reset_apply(chosen);
        let mut plan = self.new_plan(chosen);
        let mark = self.draws.binding_mark();
        self.apply_bindings(spec, chosen, &mut plan, blocks)?;
        plan.bindings = self.draws.ranges(mark);
        chosen.applied = true;
        Ok(plan)
    }

    fn reset_apply(&self, chosen: &mut Selection) {
        #[cfg(feature = "test-support")]
        if let Some(metrics) = self.metrics {
            metrics
                .draw_plans_applied
                .set(metrics.draw_plans_applied.get() + 1);
        }
        chosen.applied = false;
    }

    fn new_plan(&self, chosen: &Selection) -> DrawPlan {
        DrawPlan {
            entry: chosen.entry.clone(),
            state: chosen.state.clone(),
            bindings: BindingRanges::default(),
            facts: self.probing.then(Box::default),
            stand_ins: Vec::new(),
            unset: chosen.unset.clone(),
        }
    }

    fn clear_sampler_states(&mut self, count: usize) {
        self.draws.sampler_states.clear();
        self.draws.sampler_states.resize(count, None);
    }

    fn merge_sampler(&mut self, sampler: usize, read: sampling::Sampled) {
        let state = &mut self.draws.sampler_states[sampler];
        #[cfg(feature = "test-support")]
        if let Some(metrics) = self.metrics {
            metrics
                .sampler_states_merged
                .set(metrics.sampler_states_merged.get() + 1);
        }
        *state = Some(sampling::merge(state.as_ref(), read));
    }

    fn apply_bindings(
        &mut self,
        spec: &DrawSpec<'_>,
        chosen: &mut Selection,
        plan: &mut DrawPlan,
        blocks: &mut PackedBlocks,
    ) -> Result<(), OffscreenError> {
        let entry = &chosen.entry;
        let slots = entry.program.layout().slots();
        let mut textures = chosen.textures.iter_mut().peekable();
        self.clear_sampler_states(entry.sampler_slots.len());
        let mut any_unfiltered = false;
        for action in &entry.binding_actions {
            match *action {
                BindingAction::Uniform {
                    slot: index,
                    constant,
                } => {
                    let slot = &slots[index];
                    let constant = constant.ok_or(OffscreenError::UnsupportedBinding {
                        set: slot.set,
                        binding: slot.binding,
                        what: "a uniform buffer no parameter describes",
                    })?;
                    self.bind_constants(
                        ConstantBinding {
                            spec,
                            entry,
                            index: constant,
                            slot,
                        },
                        plan,
                        blocks,
                    )?;
                }
                BindingAction::Texture { slot: index } => {
                    let slot = &slots[index];
                    let texture = textures.next_if(|texture| texture.slot == index).ok_or(
                        OffscreenError::UnsupportedBinding {
                            set: slot.set,
                            binding: slot.binding,
                            what: "a texture no parameter names",
                        },
                    )?;
                    let (id, read) = self.bind_texture(spec, entry, slot, plan, texture)?;
                    self.draws.textures.push(id);
                    any_unfiltered |= read.unfiltered;
                    if let Some(sampler) = entry.sampler_indices[index] {
                        self.merge_sampler(sampler, read);
                    }
                }
            }
        }
        chosen.sampler_states.clone_from(&self.draws.sampler_states);
        for (index, sampler) in entry.sampler_slots.iter().enumerate() {
            self.bind_sampler(sampler, &slots[sampler.layout], index, any_unfiltered);
        }
        for input in &mut chosen.storage {
            self.bind_storage(spec, input)?;
        }
        Ok(())
    }

    /// Rebind a retained selection's plan whose invariants still hold: the same program entry
    /// and the same ordered binding actions, with every item re-placed in this build's
    /// frame-local lists and re-checked against this build's tracker. Camera and time uniform
    /// data flows through the blocks' own value check exactly as the full path checks it.
    ///
    /// The retained selection is only read for its invariant binding descriptions. All lists,
    /// tracker registrations and constant placements belong to this build. A refusal invalidates
    /// the retained marker and propagates so the caller can roll back its draw mark.
    ///
    /// # Errors
    /// Propagates a refusal from a rebind after invalidating the retained plan.
    fn reuse_applied(
        &mut self,
        spec: &DrawSpec<'_>,
        chosen: &mut Selection,
        blocks: &mut PackedBlocks,
    ) -> Result<Option<DrawPlan>, OffscreenError> {
        if !std::mem::replace(&mut chosen.applied, false) {
            return Ok(None);
        }
        let entry = chosen.entry.clone();
        let mark = self.draws.binding_mark();
        let mut plan = DrawPlan {
            entry: entry.clone(),
            state: chosen.state.clone(),
            bindings: BindingRanges::default(),
            facts: self.probing.then(Box::default),
            stand_ins: Vec::new(),
            unset: chosen.unset.clone(),
        };
        let result = self.rebind_items(spec, chosen, &entry, &mut plan, blocks);
        match result {
            Ok(()) => {
                chosen.applied = true;
                plan.bindings = self.draws.ranges(mark);
                Ok(Some(plan))
            }
            Err(error) => {
                // One invalid binding clears the retained marker; the caller rolls back
                // every resource registered before the refusal.
                chosen.applied = false;
                Err(error)
            }
        }
    }

    /// Re-place each invariant item of the retained plan into this build's lists.
    fn rebind_items(
        &mut self,
        spec: &DrawSpec<'_>,
        chosen: &mut Selection,
        entry: &Arc<ProgramEntry>,
        plan: &mut DrawPlan,
        blocks: &mut PackedBlocks,
    ) -> Result<(), OffscreenError> {
        let slots = entry.program.layout().slots();
        self.clear_sampler_states(entry.sampler_slots.len());
        let mut any_unfiltered = false;
        let mut textures = chosen.textures.iter_mut().peekable();
        for action in &entry.binding_actions {
            match *action {
                BindingAction::Uniform {
                    slot: index,
                    constant,
                } => {
                    let slot = &slots[index];
                    let constant = constant.ok_or(OffscreenError::UnsupportedBinding {
                        set: slot.set,
                        binding: slot.binding,
                        what: "a uniform buffer no parameter describes",
                    })?;
                    self.bind_constants(
                        ConstantBinding {
                            spec,
                            entry,
                            index: constant,
                            slot,
                        },
                        plan,
                        blocks,
                    )?;
                }
                BindingAction::Texture { slot: index } => {
                    let slot = &slots[index];
                    let chosen_texture = textures.next_if(|texture| texture.slot == index).ok_or(
                        OffscreenError::UnsupportedBinding {
                            set: slot.set,
                            binding: slot.binding,
                            what: "a texture no parameter names",
                        },
                    )?;
                    let (id, read) = self.bind_texture(spec, entry, slot, plan, chosen_texture)?;
                    self.draws.textures.push(id);
                    any_unfiltered |= read.unfiltered;
                }
            }
        }
        self.draws.sampler_states.clone_from(&chosen.sampler_states);
        for (index, sampler) in entry.sampler_slots.iter().enumerate() {
            self.bind_sampler(sampler, &slots[sampler.layout], index, any_unfiltered);
        }
        for input in &mut chosen.storage {
            self.bind_storage(spec, input)?;
        }
        Ok(())
    }

    fn bind_constants(
        &mut self,
        binding: ConstantBinding<'_, '_>,
        plan: &mut DrawPlan,
        blocks: &mut PackedBlocks,
    ) -> Result<(), OffscreenError> {
        let ConstantBinding {
            spec,
            entry,
            index,
            slot,
        } = binding;
        // A storage buffer is not packed from the layers' values: `require_buffers` found its
        // buffer, and `bind_storage` binds it.
        let wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            ..
        } = slot.ty
        else {
            return Ok(());
        };
        let _pack_span = BuildSpan::start(self.metrics.map(|metrics| &metrics.pack_constants));
        let target = &entry.constants[index];
        let min_len = usize::try_from(slot.min_size).unwrap_or(usize::MAX);
        let sets = DerivedSets::new(
            (self.textures, self.undeclared_textures),
            (spec.layers, spec.dots),
            &target.buffer,
        )?;
        let stack = sets.stack(spec.layers);
        let block =
            self.packed_block(spec.global_scope, (entry, index, min_len), &stack, blocks)?;
        let values = stack.values();
        let packed = &block.packed;
        if self.lists.repack.is_active() {
            let reads = stack.reads_globals(&target.buffer);
            self.lists.repack.note(
                (entry, index, min_len),
                reads,
                spec.dots.map(|dots| dots.from),
                &packed.missing,
            );
        }
        if let Some(facts) = plan.facts.as_mut() {
            facts.note_constants(&target.buffer, packed, slot.visibility, values);
        }
        plan.unset.extend(packed.missing.iter().cloned());
        let identity = Some(block.identity());
        let placed = self
            .constants
            .push_identified(&packed.bytes, identity, self.metrics)?;
        self.draws.pending.push(PendingConstant {
            set: slot.set,
            binding: slot.binding,
            visibility: slot.visibility,
            chunk: placed.chunk,
            offset: placed.offset,
            len: packed.bytes.len() as u64,
        });
        Ok(())
    }

    /// The block `entry`'s constants `index` hold for a draw, packed once for equal reads.
    pub(super) fn packed_block(
        &mut self,
        scope: GlobalScope<'_>,
        (entry, index, min_len): (&Arc<ProgramEntry>, usize, usize),
        stack: &SetStack<'_>,
        blocks: &mut PackedBlocks,
    ) -> Result<Arc<Block>, OffscreenError> {
        let values = stack.values();
        let counters = &self.runtime.counters;
        let shared = self.global_blocks.get(GlobalBlockRequest {
            scope,
            draw: blocks,
            target: BlockTarget {
                entry,
                index,
                min_len,
            },
            layers: values,
            counters,
            metrics: self.metrics,
        })?;
        Ok(match shared {
            Some(shared) => shared,
            None => blocks
                .get(
                    BlockTarget {
                        entry,
                        index,
                        min_len,
                    },
                    values,
                    counters,
                    self.metrics,
                )?
                .clone(),
        })
    }
}
