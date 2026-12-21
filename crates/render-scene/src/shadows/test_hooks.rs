//! Test-only hooks of this module's types, kept out of the production items.

use super::*;

/// The object shadow casters of `pipelines` for `settings` and `sampling`, for the captures that
/// draw casters outside a shadowed scene.
pub(crate) fn object_casters(
    pipelines: &crate::renderer::ScenePipelines,
    settings: DirectionalShadowSettings,
    sampling: worldrunner_render_plan::SceneShadowSampling,
) -> crate::object::program::Context {
    resources::object_caster(pipelines, settings, sampling)
}

pub(crate) fn wind_test_pipelines(
    device: &wgpu::Device,
    layouts: &ScenePipelines,
) -> [wgpu::RenderPipeline; crate::pipeline::PipelineKey::ALL.len()] {
    resources::depth_pipelines(
        device,
        layouts,
        DirectionalShadowSettings {
            focus_meters: glam::Vec3::ZERO,
            half_extent_meters: 4.0,
            depth_half_extent_meters: 4.0,
            resolution: 64,
            depth_bias: 0.0,
            normal_bias_meters: 0.0,
            refresh_policy: CascadeRefreshPolicy::default(),
        },
        worldrunner_render_plan::SceneShadowSampling::default(),
    )
}

impl ShadowedScene {
    /// The receiver pipelines this scene draws its colour pass from.
    pub(crate) fn receiver_pipelines_for_test(&self) -> &ScenePipelines {
        &self.pipelines
    }

    /// The object casters this scene draws its shadow maps with.
    pub(crate) fn object_caster_for_test(&self) -> &crate::object::program::Context {
        &self.object_caster
    }
}
