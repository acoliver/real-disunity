use super::{
    Presentation, Renderer, Resident, ViewerError, capture, readiness, startup::Resolved, target,
};
use std::sync::mpsc;
use worldrunner_render_scene::{SceneView, Viewport, compositor::RouteHandle, device::GpuContext};

pub(super) struct RendererParts {
    pub(super) execution: target::Execution,
    #[cfg(all(test, target_os = "linux"))]
    pub(super) instance: wgpu::Instance,
    pub(super) context: GpuContext,
    pub(super) presentation: Presentation,
    pub(super) resident: Resident,
    pub(super) viewport: Option<Viewport>,
    pub(super) errors: mpsc::Receiver<String>,
    pub(super) streaming: readiness::Streaming,
}

impl Renderer {
    pub(super) fn assemble(parts: RendererParts) -> Result<Self, ViewerError> {
        let renderer = Self {
            execution: parts.execution,
            #[cfg(all(test, target_os = "linux"))]
            instance: parts.instance,
            context: parts.context,
            presentation: parts.presentation,
            resident: parts.resident,
            viewport: parts.viewport,
            errors: parts.errors,
            clock: crate::clock::Clock::new(),
            frame_time: std::time::Duration::ZERO,
            game_screen: super::game_screen::Frames::default(),
            streaming: parts.streaming,
            first_drawable_capture: None,
            first_drawable_pending: None,
            light_capture: super::light_diagnostics::LightCaptures::default(),
            shadow_caster_report: None,
            #[cfg(test)]
            test_hooks: super::retained::test_hooks::RenderHooks::default(),
        };
        renderer.check_errors()?;
        Ok(renderer)
    }

    pub(super) fn render_depth_fitted(
        &mut self,
        view: &SceneView,
        capture_requested: bool,
        retained: Option<&capture::Products>,
    ) -> Result<Option<worldrunner_render_gpu::submission::Submitted>, ViewerError> {
        self.resident.render_depth_fitted(
            &self.context,
            view,
            &self.presentation.targets,
            self.presentation.scheduler.encoding(),
            worldrunner_render_scene::shadows::sdsm::HostFrame {
                source_frame: Some(self.streaming.captures.next_frame()),
                same_frame_capture: capture_requested,
                terms: retained.map_or(&[], capture::Products::terms),
            },
        )
    }
}

pub(super) fn surface_presentation(
    context: &GpuContext,
    policy: worldrunner_render_gpu::surface::SurfacePolicy,
    sizes: [Viewport; 2],
    resolved: &Resolved<'_>,
    route: Option<RouteHandle>,
    scene: Option<worldrunner_render_scene::compositor::GameSceneInstance>,
) -> Result<Presentation, ViewerError> {
    configured_presentation(
        context,
        policy.format,
        sizes,
        resolved.profile,
        resolved.scene.effects(),
        (
            &crate::presentation::PresentationPolicy {
                receiver_gradients: crate::presentation::receiver_reservation(resolved.shadows),
                presentation_cap_bytes: resolved.startup.presentation_cap_bytes,
                capture_pool: crate::CapturePoolPolicy::Fixed(resolved.startup.capture_pool),
                recipes: resolved.startup.recipes,
                game: resolved.startup.game.clone(),
            },
            route,
        ),
        scene,
    )
}

pub(super) fn configured_presentation(
    context: &GpuContext,
    format: wgpu::TextureFormat,
    sizes: [Viewport; 2],
    profile: crate::FrameProfile,
    effects: Option<&worldrunner_render_plan::SceneEffects>,
    (policy, route): (
        &crate::presentation::PresentationPolicy,
        Option<RouteHandle>,
    ),
    scene: Option<worldrunner_render_scene::compositor::GameSceneInstance>,
) -> Result<Presentation, ViewerError> {
    let plan = crate::presentation::PresentationPlan::new(
        context,
        format,
        sizes,
        profile,
        effects,
        (policy, route.as_ref()),
        false,
    )?;
    Presentation::from_plan(context, plan, sizes[0], policy, route, scene)
}
