//! Test-only hooks of this module's types, kept out of the production impls.

use super::Renderer;

impl Renderer {
    #[cfg(test)]
    pub(crate) fn stock_plan_statistics(
        &self,
    ) -> worldrunner_render_scene::compositor::StockPlanStatistics {
        self.presentation.scheduler.stock_plan_statistics()
    }

    /// Holds or releases delivery of ordinary capture readbacks that have already finished.
    #[cfg(feature = "test-support")]
    pub(crate) fn hold_capture_readback(&mut self, held: bool) {
        self.streaming.captures.readback_held = held;
    }
}

#[cfg(test)]
type BeforeRecipeSubmit = Box<dyn FnOnce(&wgpu::Device) + Send>;

/// What a test arranges for the next frames the renderer records.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct RenderHooks {
    /// Held at the start of every frame until the test opens it.
    pub(crate) gate: Option<crate::render_thread::gate::Gate>,
    /// Makes the next frame panic once.
    pub(crate) panic_once: bool,
    before_recipe_submit: Option<BeforeRecipeSubmit>,
}

#[cfg(test)]
impl RenderHooks {
    pub(super) fn run(&mut self) {
        if let Some(gate) = &self.gate {
            gate.pass();
        }
        assert!(
            !std::mem::take(&mut self.panic_once),
            "render thread test panic"
        );
    }

    pub(crate) fn before_recipe_submit(
        &mut self,
        hook: impl FnOnce(&wgpu::Device) + Send + 'static,
    ) {
        self.before_recipe_submit = Some(Box::new(hook));
    }

    pub(super) fn start_before_recipe_submit(&mut self, device: &wgpu::Device) {
        if let Some(hook) = self.before_recipe_submit.take() {
            hook(device);
        }
    }
}
