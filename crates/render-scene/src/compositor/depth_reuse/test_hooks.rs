//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl FrameRenderer {
    pub(crate) fn independent_depth_for_test(&mut self, device: &wgpu::Device) {
        let config = self.targets().config();
        self.chain = worldrunner_render_post::PostChain::new(
            device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            config,
            worldrunner_render_post::Resources::default(),
            self.chain.factory().clone(),
            worldrunner_render_post::SceneDepth::Independent,
        )
        .unwrap();
        self.ssao = self
            .ssao
            .as_ref()
            .map(|screen| screen.rebuilt(device, config.size).unwrap());
        self.install_reflections(device).unwrap();
        if self.water.is_some() {
            self.register_water(device).unwrap();
        }
    }

    /// Replaces depth-only metadata with metadata that computes the neutral occlusion and the
    /// whole depth hierarchy, as depth-fitting-only frames did before they owned the depth alone:
    /// the reference those frames must reproduce byte for byte.
    pub(crate) fn computed_neutral_occlusion_for_test(&mut self, device: &wgpu::Device) {
        let screen = self.ssao.as_ref().expect("prepass metadata");
        assert!(!screen.passes.computes_occlusion());
        self.ssao =
            Some(SceneMetadata::new(device, screen.size, crate::ssr::neutral_ao()).unwrap());
        self.share_metadata_depth(device);
    }
}
