use super::{RetainedDriver, RetainedHost, Session};
use crate::{
    ViewerError,
    app::Content,
    renderer::{Renderer, Shared},
};
use worldrunner_render_gpu::device::DeviceRequirements;

#[cfg(all(test, feature = "test-support"))]
mod paired_frame;

/// Request-driven retained execution without a window or event loop.
/// No frames are scheduled between calls. Call `frame` again if admission is busy,
/// and `poll` to deliver CPU work and capture completions without advancing time.
pub struct WindowlessRetained<'a> {
    session: Session<'a>,
    renderer: Renderer,
    closed: bool,
    activity: Option<crate::activity::ActivityGuard>,
}
impl RetainedHost {
    /// Starts a session with no window. With `gpu`, it runs on the device `gpu` made, which another
    /// user such as a player's offscreen work may share, and a `gpu` with no device yet has one
    /// made for the viewer's needs. With `None` the session makes a device of its own.
    ///
    /// # Errors
    /// Fails when the device cannot be made or lacks a feature the scene needs.
    pub fn windowless(
        self,
        driver: &mut impl RetainedDriver,
        gpu: Option<crate::SharedGpu>,
    ) -> Result<WindowlessRetained<'_>, ViewerError> {
        let shared = match gpu {
            Some(mut gpu) => {
                gpu.device(&self.options, &DeviceRequirements::default())?;
                gpu.into_shared()
            }
            None => None,
        };
        let ((session, renderer), activity) = self.start_windowless_with_activity(
            driver,
            crate::activity::ActivityGuard::begin,
            |host, driver| {
                initialize(
                    host,
                    driver,
                    shared,
                    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
                    None,
                )
            },
        )?;
        Ok(WindowlessRetained {
            session,
            renderer,
            closed: false,
            activity: Some(activity),
        })
    }

    /// Linux test-support startup route that proves the original initializer installed the exact
    /// cached device and untouched frame owners before its first collection. The initial scene
    /// upload must submit exactly once and settle before collection. `gpu` is consumed without
    /// calling `device`, so this route cannot acquire or substitute a device.
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub fn windowless_with_startup_proof(
        self,
        driver: &mut impl RetainedDriver,
        gpu: crate::SharedGpu,
        expectation: crate::start::WindowlessStartupExpectation,
    ) -> Result<WindowlessRetained<'_>, ViewerError> {
        let shared = gpu.into_shared_for_windowless_startup(&expectation)?;
        let expectation = expectation.expect_initial_scene_upload()?;
        let ((session, renderer), activity) = self.start_windowless_with_activity(
            driver,
            crate::activity::ActivityGuard::begin,
            |host, driver| initialize(host, driver, Some(shared), Some(expectation)),
        )?;
        Ok(WindowlessRetained {
            session,
            renderer,
            closed: false,
            activity: Some(activity),
        })
    }

    pub(crate) fn start_windowless_with_activity<'a, G, T>(
        mut self,
        driver: &'a mut dyn RetainedDriver,
        begin: impl FnOnce(&str) -> G,
        start: impl FnOnce(Self, &'a mut dyn RetainedDriver) -> Result<T, ViewerError>,
    ) -> Result<(T, G), ViewerError> {
        if self.options.window_mode != crate::WindowMode::Windowed {
            return Err(ViewerError::InvalidOptions(
                "windowless hosts support only WindowMode::Windowed",
            ));
        }
        let activity = begin(self.options.activity_reason.as_ref());
        self.input_state.window = super::input::WindowControlTarget::Windowless;
        Ok((start(self, driver)?, activity))
    }
}

fn initialize(
    mut host: RetainedHost,
    driver: &mut dyn RetainedDriver,
    shared: Option<Shared>,
    #[cfg(all(test, feature = "test-support", target_os = "linux"))] startup_proof: Option<
        crate::start::WindowlessStartupExpectation,
    >,
) -> Result<(Session<'_>, Renderer), ViewerError> {
    host.picking.windowless = true;
    host.timers.freeze();
    host.audio.null_device();
    let renderer = pollster::block_on(Renderer::windowless(&mut host, shared));
    let mut session = Session::new(host, driver);
    match renderer {
        Ok(mut renderer) => {
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            if let Some(proof) = startup_proof.as_ref()
                && (renderer.drain().is_err()
                    || !renderer.windowless_startup_untouched(proof)
                    || !renderer.windowless_startup_capacity_untouched(
                        session.host.options.frames_in_flight,
                    )
                    || !renderer.windowless_startup_untouched(proof)
                    || !session.windowless_startup_untouched())
            {
                let _ = session.shutdown();
                return Err(ViewerError::Driver(
                    "pre-collect startup owner proof refused".into(),
                ));
            }
            let pending = renderer.collect_retained(&mut session.host)?;
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            if startup_proof.is_some_and(|proof| {
                pending
                    || !renderer.windowless_startup_untouched(&proof)
                    || !session.windowless_startup_untouched()
            }) {
                let _ = session.shutdown();
                return Err(ViewerError::Driver(
                    "post-collect startup owner proof refused".into(),
                ));
            }
            let _ = pending;
            Ok((session, renderer))
        }
        Err(error) => {
            let _ = session.shutdown();
            Err(error)
        }
    }
}
impl WindowlessRetained<'_> {
    pub fn host(&self) -> &RetainedHost {
        &self.session.host
    }

    /// Whether the session has ended: the driver asked to exit, a call failed or `shutdown` ran.
    /// `frame` and `poll` fail after that.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed
    }
    pub fn host_mut(&mut self) -> &mut RetainedHost {
        &mut self.session.host
    }

    /// Advances the session's monotonic clock without dispatching or rendering.
    /// Timers and update ticks observe this time on the next `frame` or `poll`.
    pub fn advance_time(&mut self, elapsed: std::time::Duration) -> Result<(), ViewerError> {
        self.ensure_open()?;
        self.session
            .host
            .timers
            .advance(elapsed)
            .map_err(|error| ViewerError::Driver(error.to_string()))?;
        self.session.host.audio.advance(elapsed);
        Ok(())
    }

    /// The logical frame of the accumulated recipe sample submitted by the last
    /// successful `frame` call. Admission stalls, page warmup and ordinary frames
    /// yield `None`. Polling for readback does not change the submission.
    #[must_use]
    pub fn submitted_recipe_sample(&self) -> Option<u64> {
        self.session.host.render.captures.submitted_sample
    }

    /// Requests one update/submission through the same session as desktop mode.
    /// Returns false if no ordinary frame is submitted, including capture-only subframes.
    pub fn frame(&mut self) -> Result<bool, ViewerError> {
        self.session.host.render.captures.submitted_sample = None;
        if !self.begin()? {
            return Ok(false);
        }
        if self.renderer.viewport.is_none() {
            self.poll()?;
            return Ok(false);
        }
        let before = self.session.frame;
        let result = self.session.redraw(&mut self.renderer);
        if self.finish(result)? {
            self.shutdown()?;
        }
        Ok(self.session.frame != before)
    }
    /// Completes existing work and delivers notifications, without requesting a frame.
    pub fn poll(&mut self) -> Result<bool, ViewerError> {
        if !self.begin()? {
            return Ok(false);
        }
        let result = self
            .renderer
            .poll()
            .and_then(|()| self.session.poll(&mut self.renderer));
        let pending = self.finish(result)?;
        if self.session.host.exit {
            self.shutdown()?;
            return Ok(false);
        }
        Ok(pending)
    }
    fn begin(&mut self) -> Result<bool, ViewerError> {
        self.ensure_open()?;
        let result = self.session.host_ready();
        self.finish(result)?;
        if self.session.host.exit {
            self.shutdown()?;
            return Ok(false);
        }
        Ok(true)
    }

    fn finish<T>(&mut self, result: Result<T, ViewerError>) -> Result<T, ViewerError> {
        match result {
            Ok(value) => Ok(value),
            Err(error) => {
                let _ = self.shutdown();
                Err(error)
            }
        }
    }
    /// Deterministic display-scale transition without a native window. Size stays physical.
    pub fn set_display_scale(&mut self, scale_factor: f64) -> Result<(), ViewerError> {
        self.ensure_open()?;
        if !scale_factor.is_finite() || scale_factor <= 0. || scale_factor > f64::from(f32::MAX) {
            return Err(ViewerError::InvalidOptions("invalid display scale"));
        }
        self.session.input(super::RetainedInput::DisplayChanged {
            scale_factor,
            physical_size: self.session.host.size(),
        });
        let result = self.session.take_failure().map_or(Ok(()), Err);
        self.finish(result)
    }

    /// Explicit physical-pixel resize, delivered even when the surface is suspended.
    pub fn resize(&mut self, size: [u32; 2]) -> Result<(), ViewerError> {
        self.ensure_open()?;
        self.session.surface_size(size);
        let result = self.session.take_failure().map_or(Ok(()), Err);
        self.finish(result)?;
        if self.session.host.exit {
            return self.shutdown();
        }
        let result = self.renderer.resize(size);
        self.finish(result)
    }
    /// Cancels captures, notifies the driver once, and drains submitted work.
    /// Call explicitly to receive errors; drop reports unreturnable errors to stderr.
    pub fn shutdown(&mut self) -> Result<(), ViewerError> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        crate::activity::release_after(&mut self.activity, || {
            let shutdown = self.session.shutdown();
            let drain = self.renderer.drain();
            shutdown?;
            drain
        })
    }
    /// Holds the render work of every frame at `gate`.
    #[cfg(test)]
    pub(crate) fn hold_render_work(&mut self, gate: crate::render_thread::gate::Gate) {
        self.renderer.test_hooks.gate = Some(gate);
    }

    /// Makes the render work of the next frame panic.
    #[cfg(test)]
    pub(crate) fn panic_in_render_work(&mut self) {
        self.renderer.test_hooks.panic_once = true;
    }

    /// Runs `work` against the renderer. This is the one way tests reach it; once the renderer
    /// lives on its own thread the closure runs there, after a drain.
    #[cfg(test)]
    pub(crate) fn with_renderer<T>(&mut self, work: impl FnOnce(&mut Renderer) -> T) -> T {
        work(&mut self.renderer)
    }

    /// Like [`Self::with_renderer`], with the render side of the host the renderer draws against.
    #[cfg(test)]
    pub(crate) fn with_renderer_and_host<T>(
        &mut self,
        work: impl FnOnce(&mut Renderer, &mut crate::RenderHost) -> T,
    ) -> T {
        // As a frame would: main's staged inputs go in first and the renderer's effects come back.
        self.session.host.stage_render();
        let result = work(&mut self.renderer, &mut self.session.host.render);
        self.session.host.apply_render_effects();
        result
    }

    fn ensure_open(&self) -> Result<(), ViewerError> {
        if self.closed {
            return Err(ViewerError::Driver("windowless host is closed".into()));
        }
        Ok(())
    }
}
impl Drop for WindowlessRetained<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            super::session::report_shutdown_error("windowless retained", &error);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
