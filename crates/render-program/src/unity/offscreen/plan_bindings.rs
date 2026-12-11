//! Application of a selected program's bindings and constants to one draw.

use std::sync::Arc;

use crate::layout::Slot;

use super::build_metrics::BuildSpan;
use super::error::OffscreenError;
use super::frame_draws::BindingRanges;
use super::packed_blocks::PackedBlocks;
use super::plan::{BindingAction, DrawPlan, DrawSpec, PendingConstant, ProgramEntry, Services};
use super::sampling;
use super::selection::Selection;
use super::texel_size;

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
        #[cfg(feature = "test-support")]
        if let Some(metrics) = self.metrics {
            metrics
                .draw_plans_applied
                .set(metrics.draw_plans_applied.get() + 1);
        }
        chosen.applied = false;
        let entry = &chosen.entry;
        let slots = entry.program.layout().slots();
        let mut plan = DrawPlan {
            entry: entry.clone(),
            state: chosen.state.clone(),
            bindings: BindingRanges::default(),
            facts: self.probing.then(Box::default),
            stand_ins: Vec::new(),
            unset: chosen.unset.clone(),
        };
        let mut textures = chosen.textures.iter_mut().peekable();
        let mark = self.draws.binding_mark();
        self.draws.sampler_states.clear();
        self.draws
            .sampler_states
            .resize(entry.sampler_slots.len(), None);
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
                    self.bind_constants(spec, entry, constant, slot, &mut plan, blocks)?;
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
                    let (id, read) = self.bind_texture(spec, entry, slot, &mut plan, texture)?;
                    self.draws.textures.push(id);
                    any_unfiltered |= read.unfiltered;
                    if let Some(sampler) = entry.sampler_indices[index] {
                        let state = &mut self.draws.sampler_states[sampler];
                        #[cfg(feature = "test-support")]
                        if let Some(metrics) = self.metrics {
                            metrics
                                .sampler_states_merged
                                .set(metrics.sampler_states_merged.get() + 1);
                        }
                        *state = Some(sampling::merge(state.as_ref(), read));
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
        plan.bindings = self.draws.ranges(mark);
        chosen.applied = true;
        Ok(plan)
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
        self.draws.sampler_states.clear();
        self.draws
            .sampler_states
            .resize(entry.sampler_slots.len(), None);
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
                    self.bind_constants(spec, entry, constant, slot, plan, blocks)?;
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
        spec: &DrawSpec<'_>,
        entry: &Arc<ProgramEntry>,
        index: usize,
        slot: &Slot,
        plan: &mut DrawPlan,
        blocks: &mut PackedBlocks,
    ) -> Result<(), OffscreenError> {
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
        let texel_sizes = texel_size::texel_sizes(
            self.textures,
            self.undeclared_textures,
            &spec.layers,
            &target.buffer,
        );
        let mut sets = [&texel_sizes; super::steps::MAX_DRAW_LAYERS + 2];
        let layers = spec.layers.as_slice();
        for (set, layer) in sets[1..].iter_mut().zip(layers) {
            *set = &layer.values;
        }
        let end = layers.len() + 2;
        let values = &sets[1..end];
        let dots = spec
            .dots
            .map(|dots| dots.values(&target.buffer, values))
            .transpose()?;
        // The batch's own values come first: they are what the draw's variant is for.
        let values = if let Some(set) = &dots {
            sets[0] = set;
            &sets[..end]
        } else {
            values
        };
        let counters = &self.runtime.counters;
        let block = match self.global_blocks.get(
            spec.global_scope,
            blocks,
            (entry, index, min_len),
            values,
            counters,
            self.metrics,
        )? {
            Some(shared) => shared,
            None => blocks
                .get((entry, index, min_len), values, counters, self.metrics)?
                .clone(),
        };
        let packed = &block.packed;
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
}
