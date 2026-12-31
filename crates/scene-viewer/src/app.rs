use std::{sync::Arc, time::Instant};

use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, WindowEvent},
    event_loop::{ActiveEventLoop, OwnedDisplayHandle},
    window::{Window, WindowId},
};
use worldrunner_render_scene::Viewport;

use crate::{ViewerError, renderer::Shared};

mod accessibility;
mod cadence;
pub(crate) enum UserEvent {
    WorkReady,
    Accessibility(accesskit_winit::Event),
}
impl From<accesskit_winit::Event> for UserEvent {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Accessibility(event)
    }
}
pub(crate) mod surface;

pub(super) trait Content {
    fn accessibility(&mut self) -> Option<&mut crate::retained::accessibility::Accessibility> {
        None
    }
    fn accessibility_action(
        &mut self,
        _request: worldrunner_world_simulation::ui::UiAccessRequest,
    ) {
    }
    fn title(&self) -> &str;
    fn size(&self) -> [u32; 2];
    fn window_size_unit(&self) -> crate::WindowSizeUnit {
        crate::WindowSizeUnit::default()
    }
    fn window_mode(&self) -> crate::WindowMode {
        crate::WindowMode::default()
    }
    fn window_on_top(&self) -> bool {
        false
    }
    fn window_ready(&mut self, _window: Arc<Window>) {}
    #[cfg(target_os = "android")]
    fn window_detached(&mut self) {}
    fn set_work_waker(&mut self, _waker: Arc<dyn Fn() + Send + Sync>) {}
    fn next_wakeup(&self) -> Option<Instant> {
        None
    }
    fn host_ready(&mut self) -> Result<(), ViewerError> {
        Ok(())
    }
    fn device_event(&mut self, _event: &DeviceEvent) {}
    fn host(&mut self) -> &mut crate::RetainedHost;
    fn event(&mut self, event: &WindowEvent, viewport: Option<Viewport>);
    fn surface_size(&mut self, _size: [u32; 2]) {}
    fn exit_requested(&self) -> bool {
        false
    }
    fn take_failure(&mut self) -> Option<ViewerError> {
        None
    }
    fn shutdown(&mut self) -> Result<(), ViewerError> {
        Ok(())
    }
    /// The surface the session draws into, once rendering has started.
    fn surface(&mut self) -> Option<&mut dyn surface::Surface> {
        None
    }
    /// Starts rendering into `window`'s surface, with the renderer on the render thread. Returns
    /// the instance the surface was made on, which main keeps to make replacement surfaces.
    fn start_rendering(
        &mut self,
        display: OwnedDisplayHandle,
        window: Arc<Window>,
        shared: Option<Shared>,
    ) -> Result<wgpu::Instance, ViewerError>;
    /// Settles the readback of a device that was lost, before the session closes.
    fn settle_device_lost(&mut self) {}
    /// Ends the render thread once the session has shut down.
    fn end_rendering(&mut self) -> Result<(), ViewerError> {
        Ok(())
    }
    /// Progresses submitted work without simulation updates or presentation.
    /// Returns whether completion polling is still needed.
    fn poll(&mut self) -> Result<bool, ViewerError> {
        Ok(false)
    }
    /// Returns true after the final frame has been presented.
    fn redraw(&mut self) -> Result<bool, ViewerError>;
}

/// Runs the retained session on the event loop `start` made and, if it made one, its device.
pub(super) fn run_retained(
    host: crate::RetainedHost,
    driver: &mut dyn crate::RetainedDriver,
    start: crate::ViewerStart,
) -> Result<(), ViewerError> {
    run_content(Box::new(crate::retained::Session::new(host, driver)), start)
}

pub(crate) fn window_attributes(content: &dyn Content) -> winit::window::WindowAttributes {
    let attributes = content.window_mode().attributes(
        Window::default_attributes()
            .with_title(content.title())
            .with_inner_size(content.window_size_unit().creation_size(content.size()))
            .with_visible(false),
    );
    if content.window_on_top() {
        attributes.with_window_level(winit::window::WindowLevel::AlwaysOnTop)
    } else {
        attributes
    }
}

fn run_content(
    content: Box<dyn Content + '_>,
    start: crate::ViewerStart,
) -> Result<(), ViewerError> {
    let mut app = App::new(content);
    let (event_loop, shared) = start.into_parts();
    app.shared = shared;
    let proxy = event_loop.create_proxy();
    app.proxy = Some(proxy.clone());
    app.content.set_work_waker(Arc::new(move || {
        // A closed loop means the host is shutting down.
        let _ = proxy.send_event(UserEvent::WorkReady);
    }));
    let result = event_loop.run_app(&mut app).map_err(ViewerError::from);
    if app.failure.is_some() || result.is_err() {
        app.content.settle_device_lost();
    }
    let shutdown = app.content.shutdown();
    let drain = app.content.end_rendering();
    if let Some(error) = app.failure {
        return Err(error);
    }
    shutdown?;
    drain?;
    result?;
    Ok(())
}

/// Runs `content` on `event_loop` until it asks to exit, for tests that share the one event loop
/// a process can make. Shuts the content down as [`run_content`] does.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn pump_for_test(
    event_loop: &mut winit::event_loop::EventLoop<UserEvent>,
    content: Box<dyn Content + '_>,
    timeout: std::time::Duration,
) -> Result<(), ViewerError> {
    use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};

    let mut app = App::new(content);
    let proxy = event_loop.create_proxy();
    app.proxy = Some(proxy.clone());
    app.content.set_work_waker(Arc::new(move || {
        let _ = proxy.send_event(UserEvent::WorkReady);
    }));
    let mut started = PumpStart {
        app: &mut app,
        resumed: false,
    };
    let deadline = Instant::now() + timeout;
    loop {
        if started.app.failure.is_some() || started.app.content.exit_requested() {
            break;
        }
        if let PumpStatus::Exit(_) =
            event_loop.pump_app_events(Some(std::time::Duration::from_millis(1)), &mut started)
        {
            break;
        }
        if Instant::now() > deadline {
            return Err(ViewerError::Driver("windowed session timed out".into()));
        }
    }
    if app.failure.is_some() {
        app.content.settle_device_lost();
    }
    let shutdown = app.content.shutdown();
    let drain = app.content.end_rendering();
    if let Some(error) = app.failure {
        return Err(error);
    }
    shutdown?;
    drain
}

/// Starts the session on the first callback of a pumped loop. A loop that an earlier pump already
/// started never says `resumed` again, and the session makes its window there.
#[cfg(all(test, target_os = "linux"))]
struct PumpStart<'a, 'b> {
    app: &'b mut App<'a>,
    resumed: bool,
}

#[cfg(all(test, target_os = "linux"))]
impl PumpStart<'_, '_> {
    fn start(&mut self, event_loop: &ActiveEventLoop) {
        if !self.resumed {
            self.resumed = true;
            self.app.resumed(event_loop);
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
impl ApplicationHandler<UserEvent> for PumpStart<'_, '_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.start(event_loop);
    }
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        self.app.user_event(event_loop, event);
    }
    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        self.app.window_event(event_loop, id, event);
    }
    fn device_event(&mut self, event_loop: &ActiveEventLoop, id: DeviceId, event: DeviceEvent) {
        self.app.device_event(event_loop, id, event);
    }
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.start(event_loop);
        self.app.about_to_wait(event_loop);
    }
}

struct App<'a> {
    content: Box<dyn Content + 'a>,
    /// The window the session draws into, once it exists.
    window: Option<Arc<Window>>,
    failure: Option<ViewerError>,
    proxy: Option<winit::event_loop::EventLoopProxy<UserEvent>>,
    /// The device the first renderer draws on, when the start made one before the window.
    shared: Option<Shared>,
    suspended: bool,
    resize: surface::ResizeState,
}

impl<'a> App<'a> {
    fn new(content: Box<dyn Content + 'a>) -> Self {
        Self {
            content,
            window: None,
            failure: None,
            proxy: None,
            shared: None,
            suspended: false,
            resize: surface::ResizeState::default(),
        }
    }

    fn resize_surface(&mut self, size: [u32; 2]) -> Result<(), ViewerError> {
        self.resize.resize(&mut *self.content, size)?;
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        Ok(())
    }

    fn has_viewport(&mut self) -> bool {
        self.content
            .surface()
            .is_some_and(|surface| surface.viewport().is_some())
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: ViewerError) {
        self.failure = Some(error);
        event_loop.exit();
    }

    fn event_actions(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(error) = self.content.take_failure() {
            self.fail(event_loop, error);
        } else if self.content.exit_requested() {
            event_loop.exit();
        }
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) -> Result<(), ViewerError> {
        if self.suspended || !self.content.host().visibility_allows_drawing() {
            return Ok(());
        }
        if self.resize.retry(&mut *self.content)?
            && let Some(window) = &self.window
        {
            window.request_redraw();
        }
        if self.has_viewport() && self.content.redraw()? {
            event_loop.exit();
        }
        Ok(())
    }
}

impl ApplicationHandler<UserEvent> for App<'_> {
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if let UserEvent::Accessibility(event) = event {
            self.accessibility_event(event);
        }
        if let Err(error) = self.content.host_ready() {
            self.fail(event_loop, error);
            return;
        }
        self.event_actions(event_loop);
    }
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.suspended = false;
        let result = match self.window.as_ref().map(|window| window.inner_size()) {
            Some(size) => self.resize_surface([size.width, size.height]),
            None => self.create_renderer(event_loop),
        };
        if let Err(error) = result {
            self.fail(event_loop, error);
            return;
        }
        if let Some(window) = self.window.clone() {
            self.content.window_ready(window.clone());
            surface::notify(&mut *self.content);
            window.request_redraw();
        }
        self.event_actions(event_loop);
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.suspended = true;
        self.content.event(&WindowEvent::Focused(false), None);
        self.content.surface_size([0, 0]);
        #[cfg(target_os = "android")]
        {
            if let Some(accessibility) = self.content.accessibility() {
                accessibility.detach();
            }
            self.content.window_detached();
            let detached = self
                .content
                .surface()
                .map(|surface| surface.detach_surface());
            if let Some(Err(error)) = detached {
                self.fail(event_loop, error);
                return;
            }
            self.window = None;
        }
        #[cfg(not(target_os = "android"))]
        {
            if let Err(error) = self.resize_surface([0, 0]) {
                self.fail(event_loop, error);
                return;
            }
        }
        self.event_actions(event_loop);
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        self.content.device_event(&event);
        self.event_actions(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if window.id() != id {
            return;
        }
        if let Some(accessibility) = self.content.accessibility() {
            accessibility.process_event(&window, &event);
        }
        let viewport = self
            .content
            .surface()
            .and_then(|surface| surface.viewport());
        self.content.event(&event, viewport);
        if let Some(error) = self.content.take_failure() {
            self.fail(event_loop, error);
            return;
        }
        if self.content.exit_requested() {
            event_loop.exit();
            return;
        }
        match event {
            WindowEvent::Destroyed => event_loop.exit(),
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Err(error) = self.resize_surface([size.width, size.height]) {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::Occluded(false) => window.request_redraw(),
            WindowEvent::RedrawRequested if !self.content.host().occluded => {
                if let Err(error) = self.redraw(event_loop) {
                    self.fail(event_loop, error);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Err(error) = self.content.host_ready() {
            self.fail(event_loop, error);
            return;
        }
        if let Some(error) = self.content.take_failure() {
            self.fail(event_loop, error);
            return;
        }
        let Some(window) = self.window.clone() else {
            event_loop.set_control_flow(cadence::with_wakeup(
                winit::event_loop::ControlFlow::Wait,
                self.content.next_wakeup(),
            ));
            return;
        };
        let pending = match self.content.poll() {
            Ok(pending) => pending,
            Err(error) => {
                self.content.settle_device_lost();
                self.fail(event_loop, error);
                return;
            }
        };
        if self.content.exit_requested() {
            event_loop.exit();
            return;
        }
        let host = self.content.host();
        let allowed = host.visibility_allows_drawing();
        let occluded = host.occluded;
        let viewport = self.has_viewport();
        let slot_free = self
            .content
            .surface()
            .is_some_and(|surface| surface.frame_slot_free());
        let active = allowed && !self.suspended && viewport;
        let (redraw, flow) = cadence::schedule(Instant::now(), active, pending, slot_free);
        if redraw && occluded {
            // Presentation must not depend on native redraw delivery for a hidden window.
            if let Err(error) = self.redraw(event_loop) {
                self.fail(event_loop, error);
            }
        } else if redraw {
            window.request_redraw();
        }
        event_loop.set_control_flow(cadence::with_wakeup(flow, self.content.next_wakeup()));
    }
}
