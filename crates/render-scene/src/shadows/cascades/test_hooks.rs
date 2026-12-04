//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl CascadeViews {
    /// Refits cascades built by [`Self::new`], fitting casters a second time. Rendering uses
    /// [`Self::fitted`]; tests use this as the reference it must match.
    pub(crate) fn refit_depth(
        &mut self,
        gpu: &SceneGpu,
        view: &SceneView,
        settings: DirectionalShadowSettings,
        sun: Vec3,
        fitting: (
            worldrunner_render_shadow::DepthRange,
            worldrunner_render_shadow::RangeFit,
        ),
    ) -> Result<(), ShadowError> {
        if self.apply_depth_fit(view, fitting)? {
            self.fit_casters(gpu, view, settings, sun)?;
        }
        Ok(())
    }
}
