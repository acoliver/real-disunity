#[cfg(test)]
mod audio_tests;
#[cfg(test)]
pub(crate) mod drop_tests;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(all(test, feature = "test-support"))]
#[path = "session/paired_delivery/event.rs"]
mod paired_delivery_event;
#[cfg(all(test, feature = "test-support", target_os = "linux"))]
#[path = "session/paired_delivery/original.rs"]
mod paired_delivery_original;
#[cfg(test)]
pub(crate) mod pointer_tests;
#[cfg(test)]
mod refusal_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;
#[cfg(test)]
mod timer_tests;
#[cfg(test)]
mod window_control_tests;
#[cfg(test)]
mod window_level_tests;
#[cfg(test)]
mod work_tests;

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
use crate::renderer::{ExpectedPending, HostDispatch, OriginalGuard};
use crate::{
    RetainedDriver, RetainedEvent, RetainedHost, RetainedInput, RetainedTick, ViewerError,
    app::{Content, surface::Surface},
    render_thread::remote::Remote,
    renderer::{FrameOutput, Renderer, Shared},
};
use std::{sync::Arc, time::Instant};
use winit::{
    event::{DeviceEvent, DeviceId, MouseButton, Touch, TouchPhase, WindowEvent},
    event_loop::OwnedDisplayHandle,
    window::Window,
};
use worldrunner_render_scene::Viewport;

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
pub(crate) struct PairedArm {
    expected: ExpectedPending,
    original: Option<OriginalGuard>,
}

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
impl From<ExpectedPending> for PairedArm {
    fn from(expected: ExpectedPending) -> Self {
        Self {
            expected,
            original: None,
        }
    }
}

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
impl From<(ExpectedPending, OriginalGuard)> for PairedArm {
    fn from((expected, original): (ExpectedPending, OriginalGuard)) -> Self {
        Self {
            expected,
            original: Some(original),
        }
    }
}

pub(crate) struct Session<'a> {
    pub(super) host: RetainedHost,
    pub(super) driver: &'a mut dyn RetainedDriver,
    start: Instant,
    previous: Instant,
    pub(super) frame: u64,
    /// Drawn-frame events sent to the driver. `frame` also advances for capture samples.
    pub(super) completed_draws: u64,
    pending: bool,
    failure: Option<String>,
    closed: bool,
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    paired_delivery: paired_delivery_original::Delivery,
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    paired_original: Option<OriginalGuard>,
    primary_touch: Option<(DeviceId, u64)>,
    /// The surface as the render thread last reported it. Only calls to the thread refresh it, so
    /// a frame that finishes late cannot put back a view an earlier call replaced.
    surface: SurfaceView,
    /// The window, kept on main: winit's window calls are valid only on the event loop, so the
    /// render thread makes none. `None` for a windowless session and while Android has no window.
    window: Option<Arc<Window>>,
    /// The instance the window's surfaces are made on, including replacements for lost ones.
    instance: Option<wgpu::Instance>,
}

/// The surface's extent and viewport, read by main without a round trip to the render thread.
#[derive(Clone, Copy, Default)]
pub(crate) struct SurfaceView {
    extent: [u32; 2],
    viewport: Option<Viewport>,
}

impl SurfaceView {
    fn of(renderer: &Renderer) -> Self {
        Self {
            extent: renderer.surface_extent(),
            viewport: renderer.viewport,
        }
    }
}

impl<'a> Session<'a> {
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(crate) fn windowless_startup_untouched(&self) -> bool {
        let host = &self.host;
        let progress = host.progress();
        self.frame == 0
            && !self.pending
            && self.failure.is_none()
            && !self.closed
            && !host.exit
            && host.statistics.is_none()
            && progress.accepted == 0
            && progress.ready == 0
            && progress.published == 0
            && progress.queued == 0
            && host.published.world_view.is_none()
            && !progress.page_wait
            && !progress.geometry_wait
            && host.render.captures.startup_untouched()
            && host.scene.is_some()
            && host.initial_content.is_none()
            && !host.objects_stale
            && matches!(
                self.paired_delivery.dispatch_state(),
                HostDispatch::Ordinary
            )
            && self.paired_original.is_none()
            && host.offscreen_offer.is_none()
            && host.render.offscreen.is_none()
            && host.render.game_screen.is_none()
    }

    pub fn new(host: RetainedHost, driver: &'a mut dyn RetainedDriver) -> Self {
        let start = host.timer_now();
        Self {
            host,
            driver,
            start,
            previous: start,
            frame: 0,
            completed_draws: 0,
            pending: false,
            failure: None,
            closed: false,
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            paired_delivery: paired_delivery_original::Delivery::new(),
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            paired_original: None,
            primary_touch: None,
            surface: SurfaceView::default(),
            window: None,
            instance: None,
        }
    }

    fn set_window_controls(&mut self, window: std::sync::Arc<dyn super::input::WindowControls>) {
        self.host.input_state.window = super::input::WindowControlTarget::Native(window);
    }

    pub(super) fn input(&mut self, input: RetainedInput) {
        if matches!(input, RetainedInput::Focused(false)) {
            self.primary_touch = None;
        }
        for input in self.host.input(input) {
            if let Err(error) = self.notify(&RetainedEvent::Input(input)) {
                self.failure = Some(error);
                break;
            }
        }
    }

    fn touch(&mut self, touch: &Touch) {
        let id = (touch.device_id, touch.id);
        let button = |pressed| RetainedInput::Button {
            button: MouseButton::Left,
            pressed,
        };
        let position = RetainedInput::PointerMoved([touch.location.x, touch.location.y]);
        if touch.phase == TouchPhase::Started && self.primary_touch.is_none() {
            self.primary_touch = Some(id);
            self.input(position);
            self.input(button(true));
        } else if self.primary_touch == Some(id) {
            match touch.phase {
                TouchPhase::Moved => self.input(position),
                TouchPhase::Ended | TouchPhase::Cancelled => {
                    self.primary_touch = None;
                    self.input(if touch.phase == TouchPhase::Ended {
                        position
                    } else {
                        RetainedInput::PointerCancelled
                    });
                    self.input(button(false));
                }
                TouchPhase::Started => {}
            }
        }
    }
    fn committed_key_text(&mut self, text: Option<&str>, pressed: bool) {
        if !self.host.command_modifier_held()
            && !self.host.input_state.text.composing
            && let Some(input) = super::input::text::keyboard_text(text, pressed)
        {
            self.input(input);
        }
    }

    fn notify(&mut self, event: &RetainedEvent) -> Result<(), String> {
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        self.paired_delivery.observe(event);
        self.driver.event(
            &mut super::RetainedEventHost {
                host: &mut self.host,
            },
            event,
        )
    }

    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(crate) fn paired_delivery_arm(&mut self, arm: impl Into<PairedArm>) -> Result<(), ()> {
        let PairedArm { expected, original } = arm.into();
        self.paired_original = None;
        self.paired_delivery.arm(expected)?;
        self.paired_original = original;
        Ok(())
    }

    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(crate) fn paired_delivery_unlock(
        &mut self,
        expected: &crate::renderer::ExpectedPending,
    ) -> Result<(), ()> {
        self.paired_delivery.unlock(expected)
    }

    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(crate) fn paired_delivery_finish(&self) -> bool {
        self.paired_delivery.finish()
    }

    fn frame_output(
        &mut self,
        result: Result<Option<FrameOutput>, ViewerError>,
    ) -> Result<Option<FrameOutput>, ViewerError> {
        use worldrunner_render_gpu::configuration::ConfigurationError;

        match (self.host.refused_settings.take(), result) {
            (
                Some(generation),
                Err(ViewerError::Configuration(ConfigurationError::Budget { required, budget })),
            ) => {
                // No frame was submitted. Let the next tick offer a replacement rather than
                // retrying the discarded update or counting the previous image as new.
                self.pending = false;
                crate::cpu_profile::CpuProfile::abandon_update();
                self.notify(&RetainedEvent::SettingsRefused {
                    generation,
                    required,
                    budget,
                })
                .map_err(ViewerError::Driver)?;
                Ok(None)
            }
            (_, result) => result,
        }
    }

    fn take_notification(&mut self) -> Option<RetainedEvent> {
        let event = self
            .host
            .drawable_events
            .pop_front()
            .or_else(|| {
                self.host.capture_events.pop_front().map(|capture| {
                    self.host.capture_counts.undelivered -= 1;
                    capture.into_event()
                })
            })
            .or_else(|| self.host.take_replacement_event());
        if let Some(RetainedEvent::FirstPresentedDrawable { generation, .. }) = &event
            && self.host.first_drawable_request == Some(*generation)
        {
            self.host.first_drawable_request = None;
        }
        event
    }

    pub(super) fn notifications(&mut self) -> Result<(), ViewerError> {
        while let Some(event) = self.take_notification() {
            let result = self.notify(&event);
            if let Err(error) = result {
                if !self.closed {
                    return Err(ViewerError::Driver(error));
                }
                self.failure.get_or_insert(error);
            }
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<(), ViewerError> {
        self.notifications()?;
        if self.host.exit {
            return Ok(());
        }
        let now = self.host.timer_now();
        let tick = RetainedTick {
            frame: self.frame,
            elapsed: now - self.start,
            dt: now - self.previous,
        };
        self.driver
            .update(&mut self.host, &tick)
            .map_err(ViewerError::Driver)?;
        self.previous = now;
        self.pending = true;
        Ok(())
    }
}

impl Content for Session<'_> {
    fn accessibility(&mut self) -> Option<&mut super::accessibility::Accessibility> {
        Some(&mut self.host.accessibility)
    }
    fn accessibility_action(&mut self, request: worldrunner_world_simulation::ui::UiAccessRequest) {
        if let Err(error) = self.notify(&RetainedEvent::Accessibility(request)) {
            self.failure = Some(error);
        }
    }
    fn set_work_waker(&mut self, waker: std::sync::Arc<dyn Fn() + Send + Sync>) {
        self.host.work.set_waker(waker);
    }
    fn next_wakeup(&self) -> Option<Instant> {
        if self.host.exit {
            return None;
        }
        self.host
            .timers
            .next_deadline()
            .into_iter()
            .chain(self.host.audio.next_wakeup())
            .min()
    }
    fn host_ready(&mut self) -> Result<(), ViewerError> {
        if self.host.exit {
            return Ok(());
        }
        while let Some(event) = self.host.audio.take_event() {
            self.notify(&event).map_err(ViewerError::Driver)?;
            if self.host.exit {
                return Ok(());
            }
        }
        let now = self.host.timer_now();
        let due = self.host.timers.due(now);
        if self.host.work.take_ready() {
            self.notify(&RetainedEvent::WorkReady)
                .map_err(ViewerError::Driver)?;
        }
        for generation in due {
            if self.host.exit {
                break;
            }
            if let Some(handle) = self
                .host
                .timers
                .fire(generation, now)
                .map_err(|error| ViewerError::Driver(error.to_string()))?
            {
                self.notify(&RetainedEvent::Timer { handle })
                    .map_err(ViewerError::Driver)?;
            }
        }
        Ok(())
    }
    fn poll(&mut self) -> Result<bool, ViewerError> {
        self.poll_remote()
    }
    fn shutdown(&mut self) -> Result<(), ViewerError> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        self.host.exit = true;
        self.host.stop_render();
        self.host.offscreen_offer.close();
        self.host.lent().offscreen.close();
        self.host.timers.shutdown();
        self.host.audio.shutdown();
        self.host.work.shutdown();
        self.host.lent().captures.cancel();
        // Outcomes the renderer still holds come to main first, so a request fails only once.
        let returns = self.host.lent().take_returns();
        self.host.apply_returns(returns);
        if self.host.drawable_events.is_empty()
            && let Some(generation) = self.host.first_drawable_request
        {
            self.host.drawable_events.push(
                generation,
                crate::FirstPresentedDrawableOutcome::Failed(
                    crate::FirstPresentedDrawableFailure::Shutdown,
                ),
            );
        }
        self.host.cancel_preparations();
        self.notifications()?;
        let result = self.notify(&RetainedEvent::Shutdown);
        if let Some(error) = self.failure.take() {
            return Err(ViewerError::Driver(error));
        }
        result.map_err(ViewerError::Driver)
    }
    fn title(&self) -> &str {
        &self.host.options.title
    }
    fn window_size_unit(&self) -> crate::WindowSizeUnit {
        self.host.options.window_size_unit
    }
    fn window_mode(&self) -> crate::WindowMode {
        self.host.options.window_mode
    }
    fn window_on_top(&self) -> bool {
        self.host.window_level == winit::window::WindowLevel::AlwaysOnTop
    }
    fn size(&self) -> [u32; 2] {
        self.host.options.size
    }
    fn window_ready(&mut self, window: std::sync::Arc<winit::window::Window>) {
        let size = window.inner_size();
        let scale_factor = window.scale_factor();
        self.set_window_controls(window);
        self.host.native_clipboard();
        self.host.apply_text_input_area();
        self.input(RetainedInput::DisplayChanged {
            scale_factor,
            physical_size: [size.width, size.height],
        });
    }
    #[cfg(target_os = "android")]
    fn window_detached(&mut self) {
        self.host.input_state.window = super::input::WindowControlTarget::Pending;
    }

    fn device_event(&mut self, event: &DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta } = event {
            self.input(RetainedInput::RawMotion([delta.0, delta.1]));
        }
    }
    fn host(&mut self) -> &mut RetainedHost {
        &mut self.host
    }
    fn exit_requested(&self) -> bool {
        self.host.exit
    }
    fn take_failure(&mut self) -> Option<ViewerError> {
        self.failure.take().map(ViewerError::Driver)
    }
    fn surface_size(&mut self, size: [u32; 2]) {
        self.input(RetainedInput::Resized(size));
    }
    fn event(&mut self, event: &WindowEvent, _viewport: Option<Viewport>) {
        if let WindowEvent::Touch(touch) = event {
            self.touch(touch);
            return;
        }
        if let WindowEvent::ScaleFactorChanged { scale_factor, .. } = event {
            let size = self
                .host
                .input_state
                .window
                .native()
                .expect("native scale event requires window")
                .inner_size();
            self.input(RetainedInput::DisplayChanged {
                scale_factor: *scale_factor,
                physical_size: [size.width, size.height],
            });
        }
        if let Some(input) = super::input::window_input(event) {
            self.input(input);
        }
        if let WindowEvent::KeyboardInput { event, .. } = event {
            self.committed_key_text(
                event.text.as_deref(),
                event.state == winit::event::ElementState::Pressed,
            );
        }
    }
    fn redraw(&mut self) -> Result<bool, ViewerError> {
        self.redraw_remote()
    }
    fn surface(&mut self) -> Option<&mut dyn Surface> {
        Some(self)
    }
    fn start_rendering(
        &mut self,
        display: OwnedDisplayHandle,
        window: Arc<Window>,
        shared: Option<Shared>,
    ) -> Result<wgpu::Instance, ViewerError> {
        self.start_remote(display, window, shared)
    }
    fn settle_device_lost(&mut self) {
        self.settle_remote_device_lost();
    }
    fn end_rendering(&mut self) -> Result<(), ViewerError> {
        self.end_remote()
    }
}

impl Session<'_> {
    pub(super) fn needs_redraw(&self) -> bool {
        self.pending
    }

    /// Sends the next frame to the render thread and finishes the frames it already drew.
    pub(super) fn redraw_remote(&mut self) -> Result<bool, ViewerError> {
        if let Some(error) = self.failure.take() {
            return Err(ViewerError::Driver(error));
        }
        if self.finish_remote()? {
            return Ok(true);
        }
        if !self.pending {
            use crate::cpu_profile::CpuProfile;
            let flight = self
                .host
                .remote_flight
                .clone()
                .expect("a remote renderer's flight");
            CpuProfile::with_tick(&flight, || self.tick())?;
            if !self.pending || (self.host.capture_waiting() && self.finish_remote()?) {
                return Ok(true);
            }
        }
        let clock = self
            .driver
            .render_clock()
            .unwrap_or(self.host.options.render_clock);
        self.host.refused_settings = None;
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        if !matches!(
            self.paired_delivery.dispatch_state(),
            HostDispatch::Ordinary
        ) {
            return self.redraw_remote_paired(clock);
        }
        self.pre_present();
        let packet = self.host.stage_packet();
        let parked = self.host.parked_render();
        let host = &mut self.host;
        host.remote
            .as_mut()
            .expect("a remote renderer")
            .send_frame(&mut host.render, parked, packet, clock)?;
        // The update is on its way; a frame that comes back undrawn asks for it again.
        self.pending = false;
        self.finish_remote()
    }

    /// A paired-delivery frame: drawn on the render thread under the session's frozen
    /// expectation and original guard, after every frame already sent, and finished at once.
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    fn redraw_remote_paired(&mut self, clock: crate::RenderClock) -> Result<bool, ViewerError> {
        enum Paired {
            Guarded(Box<(ExpectedPending, OriginalGuard)>),
            Refuse,
        }
        let original = self.paired_original.take();
        let paired = match (self.paired_delivery.dispatch_state(), original) {
            (HostDispatch::Guarded(expected), Some(original)) => {
                original.check_deadline()?;
                Paired::Guarded(Box::new((expected.expectation().clone(), original)))
            }
            (HostDispatch::Guarded(_), None) => {
                return Err(ViewerError::Driver(
                    "paired delivery lock has no armed original guard".into(),
                ));
            }
            _ => Paired::Refuse,
        };
        self.pre_present();
        let packet = self.host.stage_packet();
        let parked = self.host.parked_render();
        let host = &mut self.host;
        let (frames, ((drawn, facts, original), returns)) = host
            .remote
            .as_mut()
            .expect("a remote renderer")
            .call_with_host(&mut host.render, parked, packet, move |renderer, render| {
                renderer.set_clock(clock);
                let (drawn, original) = match paired {
                    Paired::Guarded(guard) => {
                        let (expected, original) = *guard;
                        let guarded = (&expected, &original);
                        let drawn =
                            renderer.render_frame_paired(render, HostDispatch::Guarded(&guarded));
                        (drawn, Some(original))
                    }
                    Paired::Refuse => (
                        renderer.render_frame_paired(render, HostDispatch::Refuse),
                        None,
                    ),
                };
                let facts = FrameFacts::of(renderer, &drawn);
                (drawn, facts, original)
            })?;
        self.host.take_all(frames);
        self.host.apply_returns(returns);
        if matches!(drawn, Ok(None)) {
            self.paired_original = original;
        }
        self.finish_remote()?;
        self.finish_frame(drawn, facts)
    }

    /// Finishes every frame the render thread drew, in order.
    pub(super) fn finish_remote(&mut self) -> Result<bool, ViewerError> {
        if let Some(remote) = self.host.remote.as_mut() {
            let finished = remote.finished()?;
            self.host.take_all(finished);
        }
        if let Some(error) = self.host.remote_failure.take() {
            return Err(error);
        }
        while let Some((drawn, facts)) = self.host.finished_frames.pop_front() {
            let undrawn = matches!(drawn, Ok(None));
            self.finish_frame(drawn, facts)?;
            if undrawn {
                self.pending = true;
            }
        }
        Ok(self.host.exit)
    }

    /// Finishes the frames the render thread drew and, when it is idle, has it collect completed
    /// GPU work. Never waits for the thread: a frame in flight keeps completion polling pending.
    pub(super) fn poll_remote(&mut self) -> Result<bool, ViewerError> {
        self.finish_remote()?;
        let remote = self.host.remote.as_mut().expect("a remote renderer");
        if remote.is_lent() {
            let pending = self.collect_remote()?;
            self.notifications()?;
            return Ok(pending);
        }
        if !remote.busy() {
            let packet = self.host.stage_packet();
            self.host
                .remote
                .as_mut()
                .expect("a remote renderer")
                .collect(packet)?;
        }
        let collected = match self.host.collect_pending.take() {
            Some(pending) => pending?,
            None => false,
        };
        let busy = self
            .host
            .remote
            .as_ref()
            .is_some_and(crate::render_thread::remote::Remote::busy);
        self.notifications()?;
        Ok(collected || busy)
    }

    /// Collects completed work on the render thread without notifying the driver.
    pub(super) fn collect_remote(&mut self) -> Result<bool, ViewerError> {
        let packet = self.host.stage_packet();
        let parked = self.host.parked_render();
        let host = &mut self.host;
        let (frames, (pending, returns)) = host
            .remote
            .as_mut()
            .expect("a remote renderer")
            .call_with_host(&mut host.render, parked, packet, |renderer, render| {
                renderer
                    .poll()
                    .and_then(|()| renderer.collect_render_host(render))
            })?;
        self.host.take_all(frames);
        self.host.apply_returns(returns);
        self.finish_remote()?;
        pending
    }

    /// Main's part after the renderer drew (or did not draw) a frame: the frame's statistics and
    /// notification, the driver's notifications and a replacement for a lost surface. It reads
    /// only what the renderer reported, so it can run when a frame drawn on the render thread
    /// comes back.
    fn finish_frame(
        &mut self,
        frame_drawn: Result<Option<FrameOutput>, ViewerError>,
        facts: FrameFacts,
    ) -> Result<bool, ViewerError> {
        if let Some(output) = self.frame_output(frame_drawn)? {
            let drawn = facts.drawn.expect("a drawn frame reports its facts");
            self.completed_draws += 1;
            self.frame = drawn.submitted_frame;
            self.host.statistics = Some(super::RetainedFrameStatistics {
                frame: self.frame,
                generation: self.host.progress().published,
                ..drawn.statistics
            });
            let frame = self.frame;
            let event = match output {
                FrameOutput::Presented => RetainedEvent::Presented { frame },
                FrameOutput::Offscreen => RetainedEvent::RenderedOffscreen { frame },
            };
            self.notify(&event).map_err(ViewerError::Driver)?;
            self.frame += 1;
            self.pending = false;
        }
        self.notifications()?;
        if facts.surface_needed {
            self.replace_lost_surface()?;
        }
        Ok(self.host.exit)
    }

    /// Runs `work` on the render thread after the frames sent so far, and finishes nothing here:
    /// the frames it drew wait in the host for the next finish.
    fn call_renderer<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut Renderer) -> T + Send + 'static,
    ) -> Result<T, ViewerError> {
        let remote = self.host.remote.as_mut().expect("a remote renderer");
        let (frames, value) = remote.call(work)?;
        self.host.take_all(frames);
        Ok(value)
    }

    /// Builds the renderer on the render thread from the window's surface and startup, and
    /// returns the instance its surfaces are made on.
    fn start_remote(
        &mut self,
        display: OwnedDisplayHandle,
        window: Arc<Window>,
        shared: Option<Shared>,
    ) -> Result<wgpu::Instance, ViewerError> {
        let start = pollster::block_on(Renderer::windowed_start(
            display,
            window.clone(),
            &mut self.host,
            shared,
        ))?;
        let instance = start.instance();
        let mut remote = Remote::spawn(move || Renderer::build_windowed(start))?;
        // A synchronous game flush waits for the frames this thread has been sent.
        let drain = remote.drain_handle();
        self.driver.render_thread_drain(drain);
        let (frames, (flight, view)) =
            remote.call(|renderer| (renderer.flight().clone(), SurfaceView::of(renderer)))?;
        self.host.take_all(frames);
        self.host.remote_flight = Some(flight);
        self.surface = view;
        self.host.remote = Some(remote);
        self.window = Some(window);
        self.instance = Some(instance.clone());
        Ok(instance)
    }

    /// Tells the window a frame is about to present. Main makes the call, on the event loop, just
    /// before the frame goes to the render thread.
    fn pre_present(&self) {
        if let Some(window) = &self.window {
            window.pre_present_notify();
        }
    }

    /// Hands the render thread a surface made for the window, after it reported the surface lost.
    /// The surface is made here because a window's handle is valid only on the event loop. The
    /// renderer takes it only if it is still waiting, and reports the replacement only then.
    /// Frames already sent finish first, so no present on the old surface overlaps the new one
    /// (on macOS both would sit on the same view's layer).
    fn replace_lost_surface(&mut self) -> Result<(), ViewerError> {
        let (Some(instance), Some(window)) = (self.instance.clone(), self.window.clone()) else {
            return Ok(());
        };
        if let Some(remote) = self.host.remote.as_mut() {
            let finished = remote.settle()?;
            self.host.take_all(finished);
        }
        let surface = instance.create_surface(window)?;
        let replaced = self.call_renderer(move |renderer| {
            renderer
                .replace_surface(surface)
                .map(|replaced| (replaced, SurfaceView::of(renderer)))
        })?;
        let (replaced, view) = replaced?;
        self.surface = view;
        if replaced {
            self.input(RetainedInput::SurfaceRecreated);
        }
        Ok(())
    }

    /// Settles a readback the lost device will never finish, on the render thread, before the
    /// session closes.
    fn settle_remote_device_lost(&mut self) {
        let packet = self.host.stage_packet();
        let parked = self.host.parked_render();
        let host = &mut self.host;
        let Some(remote) = host.remote.as_mut() else {
            return;
        };
        if let Ok((frames, ((), returns))) =
            remote.call_with_host(&mut host.render, parked, packet, |renderer, render| {
                renderer.settle_render_drawable_if_device_lost(render);
            })
        {
            host.take_all(frames);
            host.apply_returns(returns);
        }
    }

    /// Waits for the render thread to finish its work and ends it, which drops the renderer there.
    fn end_remote(&mut self) -> Result<(), ViewerError> {
        let Some(remote) = self.host.remote.as_mut() else {
            return Ok(());
        };
        let frames = remote.shutdown();
        // The thread has ended, even if it failed: no flush may wait on it.
        self.driver.render_thread_drain(crate::RenderDrain::none());
        self.host.take_all(frames?);
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
impl Session<'_> {
    /// Runs `work` on the render thread after the frames sent so far, and returns its value.
    pub(crate) fn with_renderer<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut Renderer) -> T + Send + 'static,
    ) -> T {
        self.call_renderer(work)
            .expect("the render thread runs the call")
    }

    /// Runs `work` on the render thread with its host, as a frame would: main's staged inputs go
    /// in first and the render side's effects come back.
    pub(crate) fn with_renderer_and_host<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&mut Renderer, &mut crate::RenderHost) -> T + Send + 'static,
    ) -> T {
        let packet = self.host.stage_packet();
        let parked = self.host.parked_render();
        let host = &mut self.host;
        let (frames, (value, returns)) = host
            .remote
            .as_mut()
            .expect("a remote renderer")
            .call_with_host(&mut host.render, parked, packet, work)
            .expect("the render thread runs the call");
        host.take_all(frames);
        host.apply_returns(returns);
        value
    }

    /// Frames the session has finished, drawn or left offscreen.
    pub(crate) fn frames_finished_for_test(&self) -> u64 {
        self.frame
    }

    /// Sends one frame without advancing the driver, for tests whose driver must not tick.
    pub(crate) fn draw_for_test(&mut self) -> Result<bool, ViewerError> {
        self.pending = true;
        self.redraw_remote()
    }

    /// Waits for the frames and collections sent so far and finishes what came back.
    pub(crate) fn settle_for_test(&mut self) -> Result<(), ViewerError> {
        let finished = self
            .host
            .remote
            .as_mut()
            .expect("a remote renderer")
            .settle()?;
        self.host.take_all(finished);
        self.finish_remote()?;
        self.notifications()
    }
}

impl Surface for Session<'_> {
    fn extent(&self) -> [u32; 2] {
        self.surface.extent
    }
    fn viewport(&self) -> Option<Viewport> {
        self.surface.viewport
    }
    fn resize(&mut self, size: [u32; 2]) -> Result<(), ViewerError> {
        let view = self.call_renderer(move |renderer| {
            renderer.resize(size).map(|()| SurfaceView::of(renderer))
        })?;
        self.surface = view?;
        Ok(())
    }
    fn frame_slot_free(&self) -> bool {
        self.host
            .remote_flight
            .as_ref()
            .is_some_and(worldrunner_render_gpu::flight::FrameAdmission::has_free_slot)
            && self.host.remote.as_ref().is_some_and(Remote::has_room)
    }
    #[cfg(target_os = "android")]
    fn detach_surface(&mut self) -> Result<(), ViewerError> {
        self.surface = self.call_renderer(|renderer| {
            renderer.detach_surface();
            SurfaceView::of(renderer)
        })?;
        self.window = None;
        Ok(())
    }
    #[cfg(target_os = "android")]
    fn attach_surface(&mut self, window: Arc<Window>) -> Result<(), ViewerError> {
        let instance = self
            .instance
            .clone()
            .expect("a windowed session's instance");
        let surface = instance.create_surface(window.clone())?;
        let size = window.inner_size();
        let view = self.call_renderer(move |renderer| {
            renderer
                .attach_surface(surface, [size.width, size.height])
                .map(|()| SurfaceView::of(renderer))
        })?;
        self.surface = view?;
        self.window = Some(window);
        Ok(())
    }
}

/// What the renderer reports about one frame for main to finish it.
pub(crate) struct FrameFacts {
    /// Set when the frame was drawn: its submitted number and statistics (frame and generation
    /// are main's to fill in).
    pub(crate) drawn: Option<DrawnFrame>,
    /// The surface was lost and waits for main to hand over a replacement.
    pub(crate) surface_needed: bool,
}

pub(crate) struct DrawnFrame {
    pub(crate) submitted_frame: u64,
    pub(crate) statistics: super::RetainedFrameStatistics,
}

impl FrameFacts {
    pub(crate) fn of(
        renderer: &mut Renderer,
        frame_drawn: &Result<Option<FrameOutput>, ViewerError>,
    ) -> Self {
        let drawn = matches!(frame_drawn, Ok(Some(_))).then(|| DrawnFrame {
            submitted_frame: renderer.submitted_frame(),
            statistics: super::RetainedFrameStatistics {
                frame: 0,
                generation: 0,
                scene: renderer.take_statistics(),
                temporal_history_reset: renderer.temporal_history_reset(),
                presentation_budget_bytes: renderer.presentation_budget_bytes(),
                capture_pool_bytes: renderer.capture_pool_bytes(),
                resident_bytes: renderer.resident_bytes(),
                texture_tier: renderer.texture_tier(),
                upload_staging: renderer.upload_staging(),
            },
        });
        Self {
            drawn,
            surface_needed: renderer.surface_needed(),
        }
    }
}

impl Drop for Session<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            report_shutdown_error("retained session", &error);
        }
    }
}

pub(super) fn report_shutdown_error(context: &str, error: &ViewerError) {
    use std::io::Write;
    // Stderr is the crate's diagnostic channel; an I/O failure must not panic in Drop.
    let _ = writeln!(std::io::stderr(), "{context} shutdown failed: {error}");
}
