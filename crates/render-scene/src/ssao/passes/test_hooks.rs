//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl ScreenPasses {
    pub(in super::super) fn receiver_depth(
        &self,
        kernel: worldrunner_render_plan::SceneSsaoKernel,
    ) -> &wgpu::Texture {
        if matches!(
            kernel,
            worldrunner_render_plan::SceneSsaoKernel::Scalable { .. }
                | worldrunner_render_plan::SceneSsaoKernel::Spiral
        ) {
            &self
                .stages
                .iter()
                .find(|stage| stage.slot == PassSlot::OcclusionMetadata(0))
                .unwrap()
                .target
        } else {
            &self.stages[0].target
        }
    }
    pub(in super::super) fn draw_receiver_metadata(&self, context: &crate::device::GpuContext) {
        let stage = self
            .stages
            .iter()
            .find(|stage| stage.slot == PassSlot::OcclusionMetadata(0))
            .unwrap();
        super::super::tests::draw(context, &stage.pipeline, &stage.group, &stage.target);
    }
    pub(in super::super) fn draw_final_filter(&self, context: &crate::device::GpuContext) {
        let stage = self.stages.last().unwrap();
        super::super::tests::draw(context, &stage.pipeline, &stage.group, &stage.target);
    }
}
