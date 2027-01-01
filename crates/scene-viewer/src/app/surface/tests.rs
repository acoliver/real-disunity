use super::*;
use crate::{InitialContext, RetainedHost, RetainedInput, SceneContent, renderer::Shared};
use std::sync::Arc;
use winit::event_loop::OwnedDisplayHandle;

struct TestSurface {
    extent: [u32; 2],
    platform: [u32; 2],
    reconfigurations: usize,
    next_error: Option<ViewerError>,
}

impl Surface for TestSurface {
    fn extent(&self) -> [u32; 2] {
        self.extent
    }
    fn viewport(&self) -> Option<worldrunner_render_scene::Viewport> {
        None
    }
    fn resize(&mut self, size: [u32; 2]) -> Result<(), ViewerError> {
        if let Some(error) = self.next_error.take() {
            return Err(error);
        }
        self.extent = size;
        self.reconfigurations += 1;
        Ok(())
    }
    fn frame_slot_free(&self) -> bool {
        true
    }
    #[cfg(target_os = "android")]
    fn detach_surface(&mut self) -> Result<(), ViewerError> {
        Ok(())
    }
    #[cfg(target_os = "android")]
    fn attach_surface(&mut self, _window: Arc<winit::window::Window>) -> Result<(), ViewerError> {
        unreachable!("the test surface is never detached")
    }
}

struct TestContent {
    host: RetainedHost,
    surface: TestSurface,
    notifications: Vec<[u32; 2]>,
    inputs: Vec<RetainedInput>,
}

impl Content for TestContent {
    fn title(&self) -> &'static str {
        "surface handoff"
    }
    fn size(&self) -> [u32; 2] {
        self.host.size()
    }
    fn host(&mut self) -> &mut RetainedHost {
        &mut self.host
    }
    fn event(
        &mut self,
        _event: &winit::event::WindowEvent,
        _viewport: Option<worldrunner_render_scene::Viewport>,
    ) {
    }
    fn surface(&mut self) -> Option<&mut dyn Surface> {
        Some(&mut self.surface)
    }
    fn surface_size(&mut self, size: [u32; 2]) {
        self.notifications.push(size);
        self.inputs
            .extend(self.host.input(RetainedInput::Resized(size)));
    }
    fn start_rendering(
        &mut self,
        _display: OwnedDisplayHandle,
        _window: Arc<winit::window::Window>,
        _shared: Option<Shared>,
    ) -> Result<wgpu::Instance, ViewerError> {
        unreachable!("CPU-only startup handoff")
    }
    fn redraw(&mut self) -> Result<bool, ViewerError> {
        unreachable!("CPU-only startup handoff")
    }
}

fn supplied_content(extent: [u32; 2], platform: [u32; 2]) -> TestContent {
    let mut host = RetainedHost::with_initial_content(crate::tests::options(), |_| {
        Ok(SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene: crate::tests::scene(false),
            settings: None,
        })
    })
    .unwrap();
    let adapter = crate::AdapterIdentity {
        name: "synthetic".into(),
        class: crate::AdapterClass::Integrated,
        backend: wgpu::Backend::Metal,
        memory: None,
    };
    host.resolve_initial_content(InitialContext {
        adapter: &adapter,
        surface_extent: extent,
        display: None,
        presentable_backends: None,
    })
    .unwrap();
    TestContent {
        host,
        surface: TestSurface {
            extent,
            platform,
            reconfigurations: 0,
            next_error: None,
        },
        notifications: Vec::new(),
        inputs: Vec::new(),
    }
}

#[test]
fn startup_handoff_uses_renderer_extent_until_a_real_resize() {
    for (creation, later) in [
        ([640, 480], [800, 600]),
        ([0, 480], [800, 600]),
        ([640, 480], [640, 0]),
    ] {
        let mut content = supplied_content(creation, later);
        notify(&mut content);
        assert_eq!(content.notifications, vec![creation]);
        assert_eq!(content.host.size(), creation);
        assert!(content.inputs.is_empty());
        resize(&mut content, later).unwrap();
        assert_eq!(content.surface.extent, later);
        assert_eq!(content.host.size(), later);
        assert_eq!(content.inputs, resize_inputs(later));
        assert_eq!(content.host.view().unwrap().is_none(), later.contains(&0));
        resize(&mut content, creation).unwrap();
        assert_eq!(content.host.size(), creation);
        assert_eq!(
            content.inputs,
            [resize_inputs(later), resize_inputs(creation)].concat()
        );
    }
}

#[test]
fn resume_adopts_the_new_platform_extent_in_both_owners() {
    let mut content = supplied_content([0, 480], [800, 600]);
    let platform = content.surface.platform;
    resize(&mut content, platform).unwrap();
    assert_eq!(content.surface.extent, platform);
    assert_eq!(content.host.size(), platform);
    assert_eq!(content.inputs, resize_inputs(platform));
}

#[test]
fn a_window_mode_change_reconfigures_the_surface_once_at_the_reported_size() {
    let windowed = [1280, 720];
    let mut content = supplied_content(windowed, windowed);
    notify(&mut content);
    for (mode_size, count) in [([3840, 2160], 1), (windowed, 2)] {
        resize(&mut content, mode_size).unwrap();
        assert_eq!(content.surface.reconfigurations, count);
        assert_eq!(content.notifications.last(), Some(&mode_size));
        assert_eq!(content.host.size(), mode_size);
    }
    assert_eq!(content.notifications.len(), 3);
    assert_eq!(
        content.inputs,
        [resize_inputs([3840, 2160]), resize_inputs(windowed)].concat()
    );
}

fn resize_inputs(physical_size: [u32; 2]) -> Vec<RetainedInput> {
    vec![
        RetainedInput::DisplayChanged {
            scale_factor: 1.,
            physical_size,
        },
        RetainedInput::Resized(physical_size),
    ]
}

fn capacity_error() -> ViewerError {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    ViewerError::Configuration(
        worldrunner_render_gpu::configuration::ConfigurationError::Memory(MemoryRefusal {
            owner: "surface test".into(),
            class: ResourceClass::Texture,
            bytes: 16,
            free: 8,
            cause: None,
        }),
    )
}

#[test]
fn capacity_refused_resize_retries_without_publishing_until_success() {
    let mut content = supplied_content([640, 480], [640, 480]);
    let mut state = ResizeState::default();
    content.surface.next_error = Some(capacity_error());
    state.resize(&mut content, [800, 600]).unwrap();
    assert_eq!(content.surface.extent, [640, 480]);
    assert!(content.notifications.is_empty());
    assert!(!state.retry(&mut content).unwrap());
    assert_eq!(content.surface.extent, [800, 600]);
    assert_eq!(content.notifications, vec![[800, 600]]);
}

#[test]
fn newer_resize_replaces_a_refused_size() {
    let mut content = supplied_content([640, 480], [640, 480]);
    let mut state = ResizeState::default();
    content.surface.next_error = Some(capacity_error());
    state.resize(&mut content, [800, 600]).unwrap();
    state.resize(&mut content, [1024, 768]).unwrap();
    assert_eq!(content.surface.extent, [1024, 768]);
    assert_eq!(content.notifications, vec![[1024, 768]]);
    assert!(!state.retry(&mut content).unwrap());
    assert_eq!(content.surface.reconfigurations, 1);
}

#[test]
fn non_capacity_resize_error_is_returned_without_retry_state() {
    let mut content = supplied_content([640, 480], [640, 480]);
    let mut state = ResizeState::default();
    content.surface.next_error = Some(ViewerError::Driver("resize failed".into()));
    assert!(state.resize(&mut content, [800, 600]).is_err());
    assert_eq!(content.surface.extent, [640, 480]);
    assert!(content.notifications.is_empty());
    assert!(!state.retry(&mut content).unwrap());
}
