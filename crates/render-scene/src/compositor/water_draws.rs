//! The stock passes' view of the scene's water, which a game feature may draw instead.
//!
//! Water settings, its environment and its surface inputs remain available whatever a game
//! declares. Stock body resources exist only when the stock passes draw the water.
//! [`FrameRenderer::stock_water`] is the one query the stock consumers read, so each of them sees
//! water only while those passes draw it.
use super::FrameRenderer;
use crate::water::{Water, WaterRegistration};
use worldrunner_render_post::FrameError;

impl FrameRenderer {
    /// The water the stock passes draw this frame: the installed water, unless a game feature
    /// declared that it draws the water. The water pass, the water receivers, the snapshots
    /// the water reads and the water inputs of the reflections all follow this. Code that holds
    /// other fields of the renderer mutably reads
    /// `self.game.replaces.stock_water(self.water.as_ref())`, which is the same rule.
    pub(crate) fn stock_water(&self) -> Option<&Water> {
        self.game.replaces.stock_water(self.water.as_ref())
    }

    /// Registers the stock water feature, unless a game feature draws the water: then the chain
    /// carries no water feature and the frame validates as it does without water.
    pub(super) fn register_water(&mut self, device: &wgpu::Device) -> Result<(), FrameError> {
        if self.game.replaces.water {
            return Ok(());
        }
        let samples = self.targets().config().samples;
        self.chain
            .register(
                device,
                Box::new(WaterRegistration {
                    state: self.water_state.clone(),
                    samples,
                }),
            )
            .map(|_| ())
    }
    /// dielectric F0 and environment roughness, and replaceable environment specular.
    /// Sample-frequency normal/coverage, material (pixel offsets RG, scalar F0 B,
    /// environment-coordinate roughness A), and specular (camera transmittance A).
    pub fn water_receivers(
        &self,
    ) -> Option<(wgpu::TextureView, wgpu::TextureView, wgpu::TextureView)> {
        self.stock_water()
            .filter(|_| {
                self.snapshot_ready.read()[self.frame_slot]
                    .depths
                    .post_water
            })
            .map(|water| {
                let [normal, material, specular] = &water.receivers()[self.frame_slot];
                (
                    normal.create_view(&wgpu::TextureViewDescriptor::default()),
                    material.create_view(&wgpu::TextureViewDescriptor::default()),
                    specular.create_view(&wgpu::TextureViewDescriptor::default()),
                )
            })
    }
}
