//! Build scratch. Only the vector capacities survive the build; checked resources do not.

use std::ops::Range;

use worldrunner_render_post::contracts::{ResourceUse, SamplerBinding};

use super::plan::{DrawPlan, PendingConstant};
use super::sampled_payloads::{SampledPayloadId, SampledPayloads};
use super::sampling::Sampled;
use super::steps::CameraDraw;
use super::storage_buffers::PendingStorage;

#[derive(Clone, Copy)]
pub(super) struct DrawIndex(usize);

#[derive(Clone, Copy)]
pub(super) struct CameraDrawIndex(pub(super) usize);

#[derive(Default)]
pub(super) struct FrameDraws {
    plans: Vec<DrawPlan>,
    pub(super) camera: Vec<CameraDraw>,
    pub(super) pending: Vec<PendingConstant>,
    pub(super) textures: Vec<SampledPayloadId>,
    pub(super) samplers: Vec<(u32, SamplerBinding)>,
    pub(super) storage: Vec<PendingStorage>,
    pub(super) sampler_states: Vec<Option<Sampled>>,
    pub(super) sampled: SampledPayloads,
}

#[derive(Clone, Copy)]
pub(super) struct DrawMark {
    plans: usize,
    camera: usize,
    bindings: BindingMark,
}

#[derive(Clone, Copy, Default)]
pub(super) struct BindingMark {
    pending: usize,
    textures: usize,
    samplers: usize,
    storage: usize,
}

#[derive(Default)]
pub(super) struct BindingRanges {
    pub(super) pending: Range<usize>,
    pub(super) textures: Range<usize>,
    pub(super) samplers: Range<usize>,
    pub(super) storage: Range<usize>,
}

impl FrameDraws {
    pub(super) fn mark(&self) -> DrawMark {
        DrawMark {
            plans: self.plans.len(),
            camera: self.camera.len(),
            bindings: self.binding_mark(),
        }
    }

    pub(super) fn binding_mark(&self) -> BindingMark {
        BindingMark {
            pending: self.pending.len(),
            textures: self.textures.len(),
            samplers: self.samplers.len(),
            storage: self.storage.len(),
        }
    }

    pub(super) fn ranges(&self, start: BindingMark) -> BindingRanges {
        BindingRanges {
            pending: start.pending..self.pending.len(),
            textures: start.textures..self.textures.len(),
            samplers: start.samplers..self.samplers.len(),
            storage: start.storage..self.storage.len(),
        }
    }

    pub(super) fn rollback(&mut self, mark: DrawMark) {
        self.plans.truncate(mark.plans);
        self.camera.truncate(mark.camera);
        self.pending.truncate(mark.bindings.pending);
        self.textures.truncate(mark.bindings.textures);
        self.samplers.truncate(mark.bindings.samplers);
        self.storage.truncate(mark.bindings.storage);
    }

    pub(super) fn clear(&mut self) {
        self.rollback(DrawMark {
            plans: 0,
            camera: 0,
            bindings: BindingMark::default(),
        });
        self.sampled.clear();
        self.sampler_states.clear();
    }

    pub(super) fn reserve(&mut self, expected: usize) -> usize {
        self.plans.reserve(expected);
        self.camera.reserve(expected);
        self.camera.len()
    }

    pub(super) fn push_plan(&mut self, plan: DrawPlan) -> DrawIndex {
        let index = DrawIndex(self.plans.len());
        self.plans.push(plan);
        index
    }

    pub(super) fn plan(&self, index: DrawIndex) -> &DrawPlan {
        &self.plans[index.0]
    }

    pub(super) fn plan_mut(&mut self, index: DrawIndex) -> &mut DrawPlan {
        &mut self.plans[index.0]
    }

    pub(super) fn sampled_uses(&self, draw: DrawIndex) -> impl Iterator<Item = &ResourceUse> {
        self.textures[self.plan(draw).bindings.textures.clone()]
            .iter()
            .flat_map(|&id| self.sampled.uses(id))
    }

    pub(super) fn push_camera(&mut self, draw: CameraDraw) -> CameraDrawIndex {
        let index = CameraDrawIndex(self.camera.len());
        self.camera.push(draw);
        index
    }
}
