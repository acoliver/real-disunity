use super::{ActiveEventLoop, App, Arc, ViewerError, window_attributes};

impl App<'_> {
    pub(super) fn create_renderer(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(), ViewerError> {
        let window = Arc::new(event_loop.create_window(window_attributes(&*self.content))?);
        if let Some(accessibility) = self.content.accessibility() {
            let Some(proxy) = self.proxy.as_ref() else {
                return Err(ViewerError::Driver(
                    "accessibility adapter requires an active event-loop proxy".into(),
                ));
            };
            accessibility.attach(event_loop, &window, proxy.clone());
        }
        #[cfg(target_os = "android")]
        if let Some(surface) = self.content.surface() {
            surface.attach_surface(window.clone())?;
            self.window = Some(window.clone());
            window.set_visible(true);
            return Ok(());
        }
        self.content.start_rendering(
            event_loop.owned_display_handle(),
            window.clone(),
            self.shared.take(),
        )?;
        self.window = Some(window.clone());
        window.set_visible(true);
        Ok(())
    }

    pub(super) fn accessibility_event(&mut self, event: accesskit_winit::Event) {
        let Some(window) = self.window.as_ref() else {
            return;
        };
        if event.window_id != window.id() {
            return;
        }
        if let accesskit_winit::WindowEvent::ActionRequested(request) = event.window_event {
            let request = self
                .content
                .accessibility()
                .and_then(|a| a.request(request));
            if let Some(request) = request {
                self.content.accessibility_action(request);
            }
        }
    }
}
