//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Resident {
    pub(super) fn new(
        context: &GpuContext,
        scene: &RenderScene,
        shadows: Option<DirectionalShadowSettings>,
        profile: crate::FrameProfile,
    ) -> Result<Self, ViewerError> {
        Self::from_prepared(
            context,
            worldrunner_render_scene::draw::PreparedScene::new(scene)?,
            shadows,
            profile,
            None,
        )
    }
}

#[cfg(target_os = "linux")]
impl Renderer {
    /// Makes the next drawable acquisition report the surface lost, as a compositor reports a
    /// surface that went away.
    pub fn lose_surface_on_next_acquire(&mut self) {
        let target::Execution::Surface(surface) = &mut self.execution else {
            panic!("windowed renderer");
        };
        surface
            .acquisitions
            .push_back(wgpu::CurrentSurfaceTexture::Lost);
    }

    pub async fn new(
        display: OwnedDisplayHandle,
        window: Arc<Window>,
        scene: &RenderScene,
        shadows: Option<DirectionalShadowSettings>,
        profile: crate::FrameProfile,
        startup: Startup,
    ) -> Result<Self, ViewerError> {
        Self::surface(display, window, None, |_, _, _| {
            Ok(Resolved {
                scene: std::borrow::Cow::Borrowed(scene),
                shadows,
                profile,
                startup,
            })
        })
        .await
    }

    /// As [`Self::new`] with no shadows and the clamped HDR test profile, on a device made before
    /// the window.
    pub async fn new_shared(
        display: OwnedDisplayHandle,
        window: Arc<Window>,
        scene: &RenderScene,
        shared: Shared,
    ) -> Result<Self, ViewerError> {
        Self::surface(display, window, Some(shared), |_, _, _| {
            Ok(Resolved {
                scene: std::borrow::Cow::Borrowed(scene),
                shadows: None,
                profile: crate::tests::CLAMP,
                startup: 2.into(),
            })
        })
        .await
    }

    /// Draws `view` with no host. Admission and completion progress never wait for GPU work on the
    /// event thread. Only the Linux window tests (`mod tests`) draw without a host.
    pub fn render(&mut self, view: &SceneView) -> Result<bool, ViewerError> {
        let Some(ready) = self.acquire_render_frame(super::execution::SurfaceOutput::Drawable)?
        else {
            return Ok(false);
        };
        self.draw_admitted(ready, view, None, HostDispatch::ordinary())?;
        Ok(true)
    }
}
