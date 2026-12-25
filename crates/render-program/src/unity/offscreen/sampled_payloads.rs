//! Checked texture bindings and ordered read runs for the active tracker only.

use rustc_hash::FxHashMap;
use std::ops::Range;

use worldrunner_render_post::contracts::{
    AllocationKey, ResourceUse, Semantic, TextureBinding, TextureBindingKind, TextureRange, UseKind,
};

use crate::layout::Slot;

use super::error::OffscreenError;
use super::tracker::{TextureAllocation, Tracker};

#[derive(Clone, Copy)]
pub(super) struct SampledPayloadId(usize);

#[derive(Hash, PartialEq, Eq)]
pub(super) struct SampledKey {
    allocation: TextureAllocation,
    epoch: u32,
    range: TextureRange,
    dimension: wgpu::TextureViewDimension,
    sample_type: wgpu::TextureSampleType,
    set: u32,
    binding: u32,
    visibility: wgpu::ShaderStages,
}

impl SampledKey {
    pub(super) fn new(
        tracker: &Tracker,
        backing: AllocationKey,
        range: &TextureRange,
        dimension: wgpu::TextureViewDimension,
        sample_type: wgpu::TextureSampleType,
        slot: &Slot,
    ) -> Self {
        // Every tracker write advances this epoch, including writes that leave the base version
        // unchanged. Together with the full requested range it fixes the bound range, base
        // version, and every dependency run. Format is fixed by the tracker allocation.
        let (allocation, epoch) = tracker.texture_stamp(backing);
        Self {
            allocation,
            epoch,
            range: range.clone(),
            dimension,
            sample_type,
            set: slot.set,
            binding: slot.binding,
            visibility: slot.visibility,
        }
    }
}

struct Payload {
    binding: (u32, TextureBinding),
    uses: Range<usize>,
}

#[derive(Default)]
pub(super) struct SampledPayloads {
    keys: FxHashMap<SampledKey, SampledPayloadId>,
    payloads: Vec<Payload>,
    uses: Vec<ResourceUse>,
}

impl SampledPayloads {
    pub(super) fn clear(&mut self) {
        self.keys.clear();
        self.payloads.clear();
        self.uses.clear();
    }

    pub(super) fn find(&self, key: &SampledKey, tracker: &Tracker) -> Option<SampledPayloadId> {
        let id = *self.keys.get(key)?;
        let runs = self.payloads[id.0].uses.len();
        // A single run used the binding view itself; split runs each requested their own view.
        tracker.reuse_sampled_views(if runs == 1 { 1 } else { 1 + runs });
        Some(id)
    }

    pub(super) fn binding(&self, id: SampledPayloadId) -> &(u32, TextureBinding) {
        &self.payloads[id.0].binding
    }

    pub(super) fn uses(&self, id: SampledPayloadId) -> &[ResourceUse] {
        &self.uses[self.payloads[id.0].uses.clone()]
    }

    pub(super) fn register(
        &mut self,
        key: SampledKey,
        tracker: &Tracker,
        backing: AllocationKey,
        versions: Option<&[u32]>,
    ) -> Result<SampledPayloadId, OffscreenError> {
        let mut range = key.range.clone();
        let version = versions.map_or(0, |versions| versions[0]);
        if let Some(versions) = versions {
            range.mips.end = u32::try_from(versions.len()).unwrap_or(u32::MAX);
        }
        let view = tracker.shared_view(backing, range, version, Some(key.dimension))?;
        let start = self.uses.len();
        if let Some(versions) = versions.filter(|vs| vs.iter().any(|&v| v != version)) {
            self.register_runs(&key, tracker, backing, versions)?;
        } else {
            self.uses
                .push(ResourceUse::read(view.clone(), UseKind::Sampled));
        }
        let id = SampledPayloadId(self.payloads.len());
        self.payloads.push(Payload {
            binding: (
                key.set,
                TextureBinding {
                    binding: key.binding,
                    visibility: key.visibility,
                    view,
                    samples: 1,
                    semantic: Semantic::Unspecified,
                    kind: TextureBindingKind::Sampled(key.sample_type),
                },
            ),
            uses: start..self.uses.len(),
        });
        self.keys.insert(key, id);
        Ok(id)
    }

    fn register_runs(
        &mut self,
        key: &SampledKey,
        tracker: &Tracker,
        backing: AllocationKey,
        versions: &[u32],
    ) -> Result<(), OffscreenError> {
        let mut start = 0;
        for run in versions.chunk_by(|a, b| a == b) {
            let run_length = u32::try_from(run.len())
                .map_err(|_| OffscreenError::Refused("sampled mip run exceeds u32".into()))?;
            let end = start + run_length;
            let mut range = key.range.clone();
            range.mips = start..end;
            let view = tracker.shared_view(backing, range, run[0], Some(key.dimension))?;
            self.uses.push(ResourceUse::read(view, UseKind::Sampled));
            start = end;
        }
        Ok(())
    }
}
