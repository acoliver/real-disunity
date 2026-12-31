use super::FrameRenderer;
use super::retained::{ReflectionInputs, retain_reflection_inputs, retain_water_inputs};
use std::{sync::Arc, time::Duration};
use worldrunner_render_gpu::configuration::AllocationBudgetPolicy;
use worldrunner_render_plan::{SceneEnvironmentConsumers, SceneSpecularConvention};
use worldrunner_render_post::PostError;

/// Scene-owned inputs staged with a fresh frame generation.
pub struct SceneFrameConfiguration {
    pub budget: AllocationBudgetPolicy,
    pub environment: Option<EnvironmentBindings>,
    /// The deferred route handle of the scene this generation serves, registered before
    /// the game inventory installs. `None` when the scene has no deferred route.
    pub route: Option<super::super::RouteHandle>,
    /// Renderer-owned game scene shared with registration and this generation's features.
    pub scene: Option<super::super::GameSceneInstance>,
}

pub(super) enum Replacement {
    Retain,
    Rebind(Option<EnvironmentBindings>),
    NewScene(SceneFrameConfiguration),
}

impl Replacement {
    pub(super) fn keeps_scene(&self) -> bool {
        !matches!(self, Self::NewScene(_))
    }

    pub(super) fn budget(&self) -> Option<AllocationBudgetPolicy> {
        match self {
            Self::NewScene(scene) => Some(scene.budget),
            _ => None,
        }
    }

    pub(super) fn install(
        self,
        device: &wgpu::Device,
        next: &mut FrameRenderer,
        settings: &super::RendererConfiguration,
    ) -> Result<(), PostError> {
        let bindings = match self {
            Self::Retain => return Ok(()),
            Self::Rebind(bindings) => {
                next.clear_environment(device);
                if let Some(ssr) = settings.ssr.filter(|ssr| ssr.enabled) {
                    next.set_reflection_composition(crate::ssr::composition(ssr.composition));
                }
                bindings
            }
            Self::NewScene(scene) => scene.environment,
        };
        if let Some(bindings) = bindings {
            bindings.install(device, next)?;
        }
        Ok(())
    }
}

pub struct EnvironmentBindings {
    pub maps: crate::sky::preparation::PreparedEnvironmentMaps,
    pub consumers: SceneEnvironmentConsumers,
}

impl EnvironmentBindings {
    pub(super) fn install(
        self,
        device: &wgpu::Device,
        renderer: &mut FrameRenderer,
    ) -> Result<(), PostError> {
        renderer
            .set_scene_environment(device, &self.maps, self.consumers)
            .map_err(|error| PostError::Allocation(error.to_string()))
    }
}

pub(super) struct FrameContinuity {
    plan_cache: parking_lot::RwLock<crate::compositor::stock_plan::PlanCache>,
    post_time: Arc<crossbeam_utils::atomic::AtomicCell<f32>>,
    exposure_reset: Arc<crossbeam_utils::atomic::AtomicCell<bool>>,
    elapsed: f32,
    animation_time: Option<u32>,
    selected_time: Option<Duration>,
    delta: f32,
    water: Option<crate::water::Water>,
    environment_conventions: [Option<SceneSpecularConvention>; 2],
    reflection: Option<ReflectionInputs>,
}

impl FrameContinuity {
    pub(super) fn from_renderer(previous: &FrameRenderer) -> Self {
        Self {
            plan_cache: parking_lot::RwLock::new(previous.plan_cache.read().next_generation()),
            post_time: previous.post_time.clone(),
            exposure_reset: previous.exposure_reset.clone(),
            elapsed: previous.elapsed_seconds,
            animation_time: previous.animation_time,
            selected_time: previous.selected_time,
            delta: previous.frame_delta,
            water: previous.water.clone(),
            environment_conventions: previous.environment_conventions,
            reflection: previous.ssr.as_ref().map(ReflectionInputs::new),
        }
    }

    pub(super) fn install(self, device: &wgpu::Device, next: &mut FrameRenderer) {
        retain_water_inputs(next, self.water.as_ref());
        retain_reflection_inputs(device, next, self.reflection.as_ref());
        next.retain_environment_conventions(self.environment_conventions);
        next.plan_cache = self.plan_cache;
        next.post_time = self.post_time;
        next.exposure_reset = self.exposure_reset;
        next.elapsed_seconds = self.elapsed;
        next.animation_time = self.animation_time;
        next.selected_time = self.selected_time;
        next.frame_delta = self.delta;
    }
}
