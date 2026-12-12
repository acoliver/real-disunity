use std::{sync::Arc, time::Instant};

use winit::{
    application::ApplicationHandler,
    event::{DeviceEvent, DeviceId, WindowEvent},
    event_loop::ActiveEventLoop,
    window::{Window, WindowId},
};
use worldrunner_render_scene::Viewport;

use crate::{ViewerError, renderer::Renderer};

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
mod surface;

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
    /// Progresses submitted work without simulation updates or presentation.
    /// Returns whether completion polling is still needed.
    fn poll(&mut self, _renderer: &mut Renderer) -> Result<bool, ViewerError> {
        Ok(false)
    }
    /// Returns true after the final frame has been presented.
    fn redraw(&mut self, renderer: &mut Renderer) -> Result<bool, ViewerError>;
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
    if (app.failure.is_some() || result.is_err())
        && let Some(renderer) = &mut app.renderer
    {
        renderer.settle_drawable_if_device_lost(app.content.host());
    }
    let shutdown = app.content.shutdown();
    let drain = app.renderer.as_ref().map(Renderer::drain).transpose();
    cleanup(&mut app.renderer);
    if let Some(error) = app.failure {
        return Err(error);
    }
    shutdown?;
    drain?;
    result?;
    Ok(())
}

pub(super) fn poll_content(
    renderer: &mut Renderer,
    content: &mut dyn Content,
) -> Result<bool, ViewerError> {
    if let Err(error) = renderer.poll() {
        renderer.settle_drawable_if_device_lost(content.host());
        return Err(error);
    }
    content.poll(renderer)
}

pub(super) fn cleanup(renderer: &mut Option<Renderer>) {
    *renderer = None;
}

struct App<'a> {
    content: Box<dyn Content + 'a>,
    renderer: Option<Renderer>,
    failure: Option<ViewerError>,
    proxy: Option<winit::event_loop::EventLoopProxy<UserEvent>>,
    /// The device the first renderer draws on, when the start made one before the window.
    shared: Option<crate::renderer::Shared>,
    suspended: bool,
}

impl<'a> App<'a> {
    fn new(content: Box<dyn Content + 'a>) -> Self {
        Self {
            content,
            renderer: None,
            failure: None,
            proxy: None,
            shared: None,
            suspended: false,
        }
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
        if let Some(renderer) = &mut self.renderer
            && renderer.viewport.is_some()
            && self.content.redraw(renderer)?
        {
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
        let result = if let Some(renderer) = &mut self.renderer
            && renderer.window.is_some()
        {
            surface::resume(&mut *self.content, renderer)
        } else {
            self.create_renderer(event_loop)
        };
        if let Err(error) = result {
            self.fail(event_loop, error);
            return;
        }
        if let Some(renderer) = &self.renderer {
            self.content
                .window_ready(renderer.window.as_ref().expect("windowed renderer").clone());
            surface::notify(&mut *self.content, renderer);
            renderer
                .window
                .as_ref()
                .expect("windowed renderer")
                .request_redraw();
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
            if let Some(renderer) = &mut self.renderer {
                renderer.detach_surface();
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            if let Some(renderer) = &mut self.renderer
                && let Err(error) = renderer.resize([0, 0])
            {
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
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        if renderer
            .window
            .as_ref()
            .is_none_or(|window| window.id() != id)
        {
            return;
        }
        if let Some(accessibility) = self.content.accessibility() {
            accessibility
                .process_event(renderer.window.as_ref().expect("windowed renderer"), &event);
        }
        self.content.event(&event, renderer.viewport);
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
                if let Err(error) =
                    surface::resize(&mut *self.content, renderer, [size.width, size.height])
                {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::Occluded(false) => renderer
                .window
                .as_ref()
                .expect("windowed renderer")
                .request_redraw(),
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
        let Some(renderer) = &mut self.renderer else {
            event_loop.set_control_flow(cadence::with_wakeup(
                winit::event_loop::ControlFlow::Wait,
                self.content.next_wakeup(),
            ));
            return;
        };
        let pending = match poll_content(renderer, self.content.as_mut()) {
            Ok(pending) => pending,
            Err(error) => {
                self.fail(event_loop, error);
                return;
            }
        };
        if self.content.exit_requested() {
            event_loop.exit();
            return;
        }
        let host = self.content.host();
        let active =
            host.visibility_allows_drawing() && !self.suspended && renderer.viewport.is_some();
        let occluded = host.occluded;
        let (redraw, flow) =
            cadence::schedule(Instant::now(), active, pending, renderer.frame_slot_free());
        if redraw && occluded {
            // Presentation must not depend on native redraw delivery for a hidden window.
            if let Err(error) = self.redraw(event_loop) {
                self.fail(event_loop, error);
            }
        } else if redraw {
            renderer
                .window
                .as_ref()
                .expect("windowed renderer")
                .request_redraw();
        }
        event_loop.set_control_flow(cadence::with_wakeup(flow, self.content.next_wakeup()));
    }
}
