use super::{RetainedDriver, RetainedHost, Session};
use crate::{
    ViewerError,
    app::{Content, surface::Surface},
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
    /// Whether the renderer has a viewport to draw into.
    viewport: bool,
    closed: bool,
    activity: Option<crate::activity::ActivityGuard>,
    /// Drawn frames `frame` has already returned true for.
    reported_draws: u64,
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
        let ((session, viewport), activity) = self.start_windowless_with_activity(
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
            reported_draws: session.completed_draws,
            session,
            viewport,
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
        let ((session, viewport), activity) = self.start_windowless_with_activity(
            driver,
            crate::activity::ActivityGuard::begin,
            |host, driver| initialize(host, driver, Some(shared), Some(expectation)),
        )?;
        Ok(WindowlessRetained {
            reported_draws: session.completed_draws,
            session,
            viewport,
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

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
fn verify_startup_before_collect(
    session: &mut Session<'_>,
    startup_proof: Option<crate::start::WindowlessStartupExpectation>,
) -> Result<Option<crate::start::WindowlessStartupExpectation>, ViewerError> {
    let Some(proof) = startup_proof else {
        return Ok(None);
    };
    let frames_in_flight = session.host.options.frames_in_flight;
    let remote = session
        .host
        .remote
        .as_mut()
        .ok_or_else(|| ViewerError::Driver("remote renderer is not available".into()))?;
    let (_, (untouched, proof)) = remote.call(move |renderer| {
        let untouched = renderer.drain().is_ok()
            && renderer.windowless_startup_untouched(&proof)
            && renderer.windowless_startup_capacity_untouched(frames_in_flight)
            && renderer.windowless_startup_untouched(&proof);
        (untouched, proof)
    })?;
    if !untouched || !session.windowless_startup_untouched() {
        let _ = session.shutdown();
        return Err(ViewerError::Driver(
            "pre-collect startup owner proof refused".into(),
        ));
    }
    Ok(Some(proof))
}

fn initialize(
    mut host: RetainedHost,
    driver: &mut dyn RetainedDriver,
    shared: Option<Shared>,
    #[cfg(all(test, feature = "test-support", target_os = "linux"))] startup_proof: Option<
        crate::start::WindowlessStartupExpectation,
    >,
) -> Result<(Session<'_>, bool), ViewerError> {
    host.picking.windowless = true;
    host.timers.freeze();
    host.audio.null_device();
    let start = pollster::block_on(crate::renderer::WindowlessStart::of(
        &mut host,
        shared,
        crate::presentation::COLOR,
    ));
    let remote = start.and_then(|start| {
        crate::render_thread::remote::Remote::spawn(move || Renderer::build_windowless(start))
    });
    let mut session = Session::new(host, driver);
    let mut remote = match remote {
        Ok(remote) => remote,
        Err(error) => {
            let _ = session.shutdown();
            return Err(error);
        }
    };
    session.host.initial_scene = None;
    let drain = remote.drain_handle();
    session.driver.render_thread_drain(drain);
    let (_, (flight, viewport)) =
        remote.call(|renderer| (renderer.flight().clone(), renderer.viewport.is_some()))?;
    session.host.remote_flight = Some(flight);
    session.host.remote = Some(remote);
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    let startup_proof = verify_startup_before_collect(&mut session, startup_proof)?;
    let pending = session.collect_remote()?;
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    if let Some(proof) = startup_proof {
        let (_, untouched) = session
            .host
            .remote
            .as_mut()
            .expect("remote")
            .call(move |renderer| renderer.windowless_startup_untouched(&proof))?;
        if pending || !untouched || !session.windowless_startup_untouched() {
            let _ = session.shutdown();
            return Err(ViewerError::Driver(
                "post-collect startup owner proof refused".into(),
            ));
        }
    }
    let _ = pending;
    Ok((session, viewport))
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

    /// Whether an undrawn submission is ready to be retried by `frame`.
    #[must_use]
    pub fn needs_redraw(&self) -> bool {
        !self.closed && self.viewport && self.session.needs_redraw()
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

    /// The logical frame of a recipe sample submitted by the last successful `frame` call.
    /// Admission stalls, ordinary frames and page warmup return `None`; polling for readback
    /// does not change the submission.
    #[must_use]
    pub fn submitted_recipe_sample(&self) -> Option<u64> {
        self.session.host.submitted_sample
    }

    /// Requests one update, and returns true once for each ordinary frame that has been drawn,
    /// including one that `poll` finished. Returns false when there is no room for a frame, when
    /// the frame it sent is still being drawn, and for the subframes of an accumulated capture.
    /// While a capture is outstanding, waits for the frame it sent, so that the frame's event is
    /// delivered before the next update. While a capture waits for the frame that takes it,
    /// earlier draws stay unreported, so that a caller never counts one as the captured frame.
    pub fn frame(&mut self) -> Result<bool, ViewerError> {
        self.session.host.submitted_sample = None;
        if !self.begin()? {
            return Ok(self.take_draw());
        }
        if !self.viewport {
            self.poll()?;
            return Ok(self.report_draw());
        }
        let finished = self.session.finish_remote();
        if self.close_on_exit(finished)? {
            return Ok(self.take_draw());
        }
        if !Surface::frame_slot_free(&self.session) {
            return Ok(self.report_draw());
        }
        let sent = self.session.redraw_remote();
        if self.close_on_exit(sent)? {
            return Ok(self.take_draw());
        }
        if self.session.host.capture_pending() {
            let settled = self.settle_session();
            if self.close_on_exit(settled)? {
                return Ok(self.take_draw());
            }
        }
        if self.session.host.submitted_sample.is_some() {
            return Ok(false);
        }
        Ok(self.report_draw())
    }

    /// Reports a drawn frame unless a capture still waits for the frame that takes it.
    fn report_draw(&mut self) -> bool {
        !self.session.host.capture_waiting() && self.take_draw()
    }

    /// Whether a drawn frame has not been reported yet; reports one.
    fn take_draw(&mut self) -> bool {
        let drawn = self.reported_draws < self.session.completed_draws;
        self.reported_draws += u64::from(drawn);
        drawn
    }

    /// Ends the run on an error or when the driver asked to exit.
    fn close_on_exit(&mut self, result: Result<bool, ViewerError>) -> Result<bool, ViewerError> {
        let exit = self.finish(result)?;
        if exit {
            self.shutdown()?;
        }
        Ok(exit)
    }

    /// Waits for the frames sent so far, finishes them and reports a requested exit.
    fn settle_session(&mut self) -> Result<bool, ViewerError> {
        let host = &mut self.session.host;
        if let Some(remote) = host.remote.as_mut() {
            let finished = remote.settle()?;
            host.take_all(finished);
        }
        self.session.finish_remote()?;
        self.session.notifications()?;
        Ok(self.session.host.exit)
    }

    /// Completes existing work and delivers notifications, without requesting a frame.
    pub fn poll(&mut self) -> Result<bool, ViewerError> {
        if !self.begin()? {
            return Ok(false);
        }
        let result = self.session.poll_remote();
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
        let result =
            self.call(move |renderer| renderer.resize(size).map(|()| renderer.viewport.is_some()));
        let viewport = self.finish(result.and_then(|resized| resized))?;
        self.viewport = viewport;
        Ok(())
    }
    /// Cancels captures, notifies the driver once, and drains submitted work.
    /// Call explicitly to receive errors; drop reports unreturnable errors to stderr.
    pub fn shutdown(&mut self) -> Result<(), ViewerError> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let result = crate::activity::release_after(&mut self.activity, || {
            let shutdown = self.session.shutdown();
            // The renderer drains its GPU work here and stays until the run is dropped, as it did
            // when the run owned it; dropping the remote ends the thread.
            let drain = match self.session.host.remote.as_mut() {
                Some(remote) => remote
                    .call(|renderer| renderer.drain())
                    .and_then(|(_, drained)| drained),
                None => Ok(()),
            };
            shutdown?;
            drain
        });
        // The session is over: no flush may wait on a thread that has ended.
        self.session
            .driver
            .render_thread_drain(crate::RenderDrain::none());
        result
    }

    /// Like [`Self::frame`], then waits for the render thread to draw the frames sent so far and
    /// finishes them. Returns whether a frame was drawn, for tests that inspect its results.
    #[cfg(any(test, feature = "test-support"))]
    pub fn frame_settled(&mut self) -> Result<bool, ViewerError> {
        let before = self.session.frame;
        self.frame()?;
        self.settle()?;
        self.reported_draws = self.session.completed_draws;
        Ok(self.session.frame != before)
    }

    /// Like [`Self::poll`], then waits for the collection it queued and delivers what completed.
    #[cfg(any(test, feature = "test-support"))]
    pub fn poll_settled(&mut self) -> Result<bool, ViewerError> {
        self.ensure_open()?;
        self.poll()?;
        if self.closed {
            return Ok(false);
        }
        self.settle()?;
        if self.closed {
            return Ok(false);
        }
        self.poll()
    }

    /// Waits for the frames sent so far and finishes them on main.
    #[cfg(any(test, feature = "test-support"))]
    pub fn settle(&mut self) -> Result<(), ViewerError> {
        if self.closed {
            return Ok(());
        }
        let result = self.settle_session().map(|_| ());
        self.finish(result)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn drawn_frames(&self) -> u64 {
        self.session.frame
    }

    /// Holds or releases delivery of capture readbacks that have already finished, so a test can
    /// draw another frame or end the run before a capture arrives.
    #[cfg(feature = "test-support")]
    pub fn hold_capture_readback(&mut self, held: bool) -> Result<(), ViewerError> {
        self.call(move |renderer| renderer.hold_capture_readback(held))
    }

    /// Holds the render work of every frame at `gate`.
    #[cfg(test)]
    pub(crate) fn hold_render_work(&mut self, gate: crate::render_thread::gate::Gate) {
        let _ = self.call(move |renderer| renderer.test_hooks.gate = Some(gate));
    }

    /// Makes the render work of the next frame panic.
    #[cfg(test)]
    pub(crate) fn panic_in_render_work(&mut self) {
        let _ = self.call(|renderer| renderer.test_hooks.panic_once = true);
    }

    /// Takes every free frame slot with submitted work that only a poll of the device completes.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fill_frame_slots(&mut self) -> Result<(), ViewerError> {
        self.call(|renderer| renderer.fill_frame_slots())
    }

    /// Runs `work` against the renderer. This is the one way tests reach it; once the renderer
    /// lives on its own thread the closure runs there, after a drain.
    #[cfg(test)]
    pub(crate) fn with_renderer<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut Renderer) -> T + Send + 'static,
    ) -> T {
        self.call(work).expect("the render thread runs the call")
    }

    /// Runs `work` on the render thread after the frames sent so far, and finishes those frames.
    fn call<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut Renderer) -> T + Send + 'static,
    ) -> Result<T, ViewerError> {
        let remote = self
            .session
            .host
            .remote
            .as_mut()
            .expect("a remote renderer");
        let (frames, value) = remote.call(work)?;
        self.session.host.take_all(frames);
        Ok(value)
    }

    /// Like [`Self::with_renderer`], with the render side of the host the renderer draws against.
    #[cfg(test)]
    pub(crate) fn with_renderer_and_host<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut Renderer, &mut crate::RenderHost) -> T + Send + 'static,
    ) -> T {
        // As a frame would: main's staged inputs go in first and the renderer's effects come back.
        let host = &mut self.session.host;
        let packet = host.stage_packet();
        let parked = host.parked_render();
        let remote = host.remote.as_mut().expect("a remote renderer");
        let (frames, (value, returns)) = remote
            .call_with_host(&mut host.render, parked, packet, work)
            .expect("the render thread runs the call");
        host.take_all(frames);
        host.apply_returns(returns);
        value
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
