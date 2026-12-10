//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl FrameRenderer {
    pub(crate) fn install_water(
        &mut self,
        context: &crate::device::GpuContext,
        settings: worldrunner_render_plan::SceneWaterBody,
    ) -> Result<(), FrameError> {
        self.install_water_bodies(context.device(), context.submission(), vec![settings])
    }

    /// Existing pixel-centre linear metre depth and normal coverage for shadow
    /// statistics. Callers rebind after resize; no additional prepass is allocated.
    pub(crate) fn depth_statistics_source(
        &self,
    ) -> Result<Option<(AttachmentView, AttachmentView)>, FrameError> {
        use crate::frame::metadata::FrameProduct;
        self.ssao
            .as_ref()
            .map(|source| {
                let levels = source.passes.depth_levels();
                Ok((
                    FrameProduct::linear_depth(0).attachment(levels[0])?,
                    FrameProduct::normals().attachment(&source.normals)?,
                ))
            })
            .transpose()
    }
}

impl FrameRenderer {
    pub(crate) fn taa_depth_history(&self) -> wgpu::Texture {
        self.chain
            .factory()
            .taa_depth_history()
            .expect("native TAA depth history")
    }
}
