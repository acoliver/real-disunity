//! Stock-only operations, without allocation-changing access to the renderer.
use super::{ConfiguredFrameRenderer, FrameRenderer};
use crate::compositor::snapshot_capture::ComposedCapture;
use crate::compositor::{FrameInput, PassPlan};
use worldrunner_render_post::{BorrowedFeature, FrameError, PostError};
#[cfg(test)]
mod test_hooks;

/// Restricted stock composition. It runs the stock frame and the features the configuration
/// inventoried in [`RendererConfiguration::game_passes`](super::RendererConfiguration::game_passes);
/// no other feature reaches a frame through it.
///
/// ```compile_fail
/// # use worldrunner_render_scene::compositor::FrameEncoding;
/// fn custom(mut frame: FrameEncoding<'_>, device: &wgpu::Device,
///           encoder: &mut wgpu::CommandEncoder,
///           features: &mut [worldrunner_render_post::BorrowedFeature<'_>]) {
///     frame.encode(device, encoder, &[], &[], features);
/// }
/// ```
pub struct FrameEncoding<'a>(&'a mut FrameRenderer);
impl FrameRenderer {
    /// The game's declared targets of this generation; none are declared without an inventory.
    pub(crate) fn game_targets(&self) -> crate::compositor::GameTargets {
        crate::compositor::GameTargets::new(self.game.store.clone().unwrap_or_default())
    }
    pub(crate) fn timing_state(&self) -> worldrunner_render_post::TimingState {
        self.chain.timing_state()
    }
    pub fn encoding(&mut self) -> FrameEncoding<'_> {
        FrameEncoding(self)
    }
}
impl ConfiguredFrameRenderer {
    pub fn game_submitted(
        &self,
        submission: super::super::GameSubmission,
    ) -> super::super::GameReturns {
        self.state.current().game_submitted(submission)
    }

    /// Replays opaque terms with this frame's AO and environment bindings.
    pub fn encode_term_capture(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        capture: &crate::compositor::terms::TermCapture,
        scene: &crate::draw::SceneGpu,
        shadow: Option<super::super::terms::ShadowBinding<'_>>,
    ) -> Result<(), FrameError> {
        capture.encode_with_frame(
            device,
            encoder,
            scene,
            super::super::terms::FrameBindings {
                shadow,
                frame: Some(self.state.current()),
            },
        )
    }
    /// Borrows an existing configured frame product without allocating a target.
    pub fn feature_target(&self, feature: super::super::FeatureTarget) -> Option<&wgpu::Texture> {
        self.state.current().feature_target(feature)
    }

    pub fn feature_capture(
        &self,
        feature: super::super::FeatureTarget,
    ) -> Option<super::super::FeatureCapture<'_>> {
        self.state.current().feature_capture(feature)
    }

    pub fn set_clear_color(&mut self, color: wgpu::Color) -> Result<(), PostError> {
        self.state.current_mut().set_clear_color(color)?;
        self.settings.clear_color = color;
        Ok(())
    }
    pub fn encoding(&mut self) -> FrameEncoding<'_> {
        FrameEncoding(self.state.current_mut())
    }
    /// Restores the stock empty bindings for consumers not supplied by a scene.
    pub fn clear_environment(&mut self, device: &wgpu::Device) {
        self.state.current_mut().clear_environment(device);
        if let Some(settings) = self.settings.ssr.filter(|s| s.enabled) {
            self.state
                .current_mut()
                .set_reflection_composition(crate::ssr::composition(settings.composition));
        }
    }
    /// Retains submitted, host-budgeted environment map views without allocating storage.
    pub fn set_water_environment(
        &mut self,
        maps: &crate::sky::preparation::PreparedEnvironmentMaps,
    ) -> Result<(), crate::sky::preparation::PreparationError> {
        self.state.current_mut().set_water_environment(maps)
    }
    pub fn set_reflection_environment(
        &mut self,
        device: &wgpu::Device,
        maps: &crate::sky::preparation::PreparedEnvironmentMaps,
    ) -> Result<(), crate::sky::preparation::PreparationError> {
        self.state
            .current_mut()
            .set_reflection_environment(device, maps)
    }
    /// Installs retained scene maps only for the selected consumers.
    pub fn set_scene_environment(
        &mut self,
        device: &wgpu::Device,
        maps: &crate::sky::preparation::PreparedEnvironmentMaps,
        consumers: worldrunner_render_plan::SceneEnvironmentConsumers,
    ) -> Result<(), crate::sky::preparation::PreparationError> {
        self.state
            .current_mut()
            .set_scene_environment(device, maps, consumers)
    }

    pub fn set_reflection_composition(
        &mut self,
        composition: worldrunner_render_lighting::reflections::Composition,
    ) {
        self.state
            .current_mut()
            .set_reflection_composition(composition);
    }
    pub fn water_receivers(
        &self,
    ) -> Option<(wgpu::TextureView, wgpu::TextureView, wgpu::TextureView)> {
        self.state.current().water_receivers()
    }
    pub fn targets(&self) -> &worldrunner_render_post::FrameTargets {
        self.state.current().targets()
    }
    /// The targets the game's factories declared, as the live generation holds them. A
    /// renderer built from a clone of the inventory has targets of its own.
    pub fn game_targets(&self) -> crate::compositor::GameTargets {
        self.state.current().game_targets()
    }

    /// The deferred route handle of the live generation, when one is registered.
    pub fn route_handle(&self) -> Option<crate::compositor::RouteHandle> {
        self.state.current().game.route.clone()
    }

    /// The projection jitter the configuration selected, `None` when the scene passes render
    /// unjittered. Derived from the settings on construction and on every reconfiguration.
    pub fn projection_jitter(&self) -> Option<worldrunner_render_post::ProjectionJitter> {
        self.state.current().projection_jitter()
    }
    /// Discards the previous-frame camera, for camera cuts; the jitter sequence restarts.
    pub fn reset_temporal_history(&self) {
        self.state.current().reset_temporal_history();
    }
    /// Sequence position of the next frame, counting submitted frames since the last reset.
    pub fn projection_jitter_index(&self) -> u64 {
        self.state.current().projection_jitter_index()
    }
    /// Whether the next frame has a previous camera to reproject from.
    pub fn has_temporal_history(&self) -> bool {
        self.state.current().has_temporal_history()
    }
    pub fn set_frame_time(&mut self, time: std::time::Duration) {
        self.state.current_mut().set_frame_time(time);
    }
    pub fn set_frame_delta(&mut self, delta: f32) -> Result<(), PostError> {
        self.state.current_mut().set_frame_delta(delta)
    }
    pub fn reset_exposure(&self) {
        self.state.current().reset_exposure();
    }
    pub fn encode_output(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
    ) -> Result<(), PostError> {
        self.state.current().encode_output(encoder, output)
    }
    pub fn encode_resolve(&self, encoder: &mut wgpu::CommandEncoder) {
        self.state.current().encode_resolve(encoder);
    }
    pub fn begin_timing(
        &self,
        frame_id: u64,
    ) -> Result<(), worldrunner_render_gpu::submission::TransactionError> {
        self.state.current().begin_timing(frame_id)
    }
    pub fn take_timings(
        &self,
    ) -> Result<Vec<worldrunner_render_post::FrameTiming>, worldrunner_render_post::TimingError>
    {
        self.state.current().take_timings()
    }
    pub fn unavailable_timing_passes(&self) -> u64 {
        self.state.current().unavailable_timing_passes()
    }
    pub fn dropped_timing_frames(&self) -> u64 {
        self.state.current().dropped_timing_frames()
    }
}
impl FrameEncoding<'_> {
    /// Selects the host's current world-space triangle list for composition.
    pub fn set_world_procedural_frame(
        &mut self,
        frame: Option<
            std::sync::Arc<worldrunner_render_plan::world_procedural::WorldProceduralFrame>,
        >,
    ) {
        self.0.set_world_procedural_frame(frame);
    }

    /// Captures the live staged overlay owner state before presentation encoding.
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    pub fn overlay_owner_snapshot(
        &self,
        layer_slot: usize,
        output: &wgpu::TextureView,
    ) -> Option<super::super::overlay::OverlayOwnerSnapshot> {
        self.0.overlay_owner_snapshot(layer_slot, output)
    }

    /// Encodes a resident unshadowed scene through the feature boundary.
    /// Checked attachments retain their selected mip, array layer and view format.
    /// The submission and abandonment rules of [`FrameRenderer`] apply.
    ///
    /// This is [`prepare_stock_scene`](super::super::prepare_stock_scene) encoded alone: callers
    /// that add passes or features of their own prepare the stock scene themselves and forward
    /// its offscreen operations to [`FrameRenderer::encode_frame`].
    pub fn encode_scene(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: crate::compositor::PrefixScene<'_>,
        attachments: crate::compositor::ColorDepth<'_>,
        frame: crate::frame::FrameUniform,
    ) -> Result<(), FrameError> {
        let mut stock =
            super::super::prepare_stock_scene(self.0, device, encoder, scene, attachments, frame)?;
        let plan = stock.plan();
        let (passes, views) = (plan.entries.declared().into_owned(), plan.views.to_vec());
        let (declaration, frame) = (stock.declaration(), stock.frame());
        let offscreen = stock.take_offscreen_operations();
        let mesh_alpha = stock.mesh_alpha;
        self.0.encode_authored_frame(
            device,
            encoder,
            ComposedCapture {
                plan: PassPlan {
                    passes: &passes,
                    views: &views,
                },
                program: offscreen.as_deref(),
                features: &mut [BorrowedFeature {
                    declaration,
                    prepared: &mut stock,
                }],
                input: &super::super::ComposedFrameInput {
                    frame: FrameInput {
                        uniform: frame,
                        shadow: None,
                    },
                    mesh_alpha: Some(mesh_alpha),
                },
            },
        )
    }
    /// The pass that shows a game screen named `resource` in the renderer's scene colour format.
    /// Build it once and reuse it for every frame that shows a screen.
    ///
    /// # Errors
    /// Fails when the device cannot build the composite for that format.
    pub fn game_screen_pass(
        &self,
        device: &wgpu::Device,
        resource: worldrunner_render_post::ResourceRef,
    ) -> Result<super::super::GameScreenPass, FrameError> {
        super::super::GameScreenPass::new(&*self.0, device, resource)
    }
    /// Encodes a frame whose scene is the game's screen, in place of
    /// [`Self::encode_scene`]'s stock scene. The scene's admitted offscreen operations run before
    /// the screen is sampled; its UI overlay draws over it in the output stage.
    pub fn encode_game_screen(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: &mut crate::draw::SceneGpu,
        frame: super::super::GameScreenFrame<'_>,
    ) -> Result<(), FrameError> {
        super::super::game_screen_frame::encode_game_screen(self.0, device, encoder, scene, frame)
    }
    /// Captures terms before the fitted frame releases transaction-owned scene state.
    pub fn render_depth_fitted(
        &mut self,
        context: &crate::device::GpuContext,
        view: &crate::SceneView,
        attachments: crate::compositor::ColorDepth<'_>,
        frame: crate::shadows::sdsm::HostFrame<'_>,
        scene: &mut crate::shadows::ShadowedScene,
    ) -> Result<crate::shadows::sdsm::FittedFrame, crate::shadows::ShadowError> {
        scene.render_depth_fitted_host(context, view, attachments, frame, self.0)
    }
    pub fn encode_shadowed(
        &mut self,
        context: &crate::device::GpuContext,
        view: &crate::SceneView,
        attachments: crate::compositor::ColorDepth<'_>,
        encoder: &mut wgpu::CommandEncoder,
        scene: &mut crate::shadows::ShadowedScene,
    ) -> Result<(), crate::shadows::ShadowError> {
        scene.encode_with(context, view, attachments, encoder, self.0)
    }
}
