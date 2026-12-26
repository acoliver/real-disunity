use super::*;
use std::{cell::RefCell, rc::Rc};

struct Consumer(Rc<RefCell<Vec<RetainedEvent>>>);
impl RetainedDriver for Consumer {
    fn update(&mut self, _host: &mut RetainedHost, _tick: &RetainedTick) -> Result<(), String> {
        Ok(())
    }
    fn event(
        &mut self,
        _host: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        self.0.borrow_mut().push(event.clone());
        Ok(())
    }
}

#[test]
fn supplied_initial_extent_is_not_delivered_again_but_later_resize_is() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = Consumer(events.clone());
    let mut host = RetainedHost::with_initial_content(crate::tests::options(), |_| {
        Ok(crate::SceneContent {
            camera: crate::tests::START_CAMERA,
            game: crate::GameRendering::default(),
            scene: crate::tests::scene(false),
            settings: None,
        })
    })
    .unwrap();
    let identity = crate::AdapterIdentity {
        name: "synthetic".into(),
        class: crate::AdapterClass::Integrated,
        backend: wgpu::Backend::Metal,
        memory: None,
    };
    host.resolve_initial_content(crate::InitialContext {
        adapter: &identity,
        surface_extent: crate::tests::options().size,
        display: None,
        presentable_backends: None,
    })
    .unwrap();
    let initial = host.size();
    let later = [initial[0] + 1, initial[1] + 1];
    let mut session = Session::new(host, &mut driver);
    session.surface_size(initial);
    session.event(
        &WindowEvent::Resized(winit::dpi::PhysicalSize::new(initial[0], initial[1])),
        None,
    );
    assert!(events.borrow().is_empty());
    session.surface_size(later);
    assert_eq!(
        *events.borrow(),
        vec![
            RetainedEvent::Input(RetainedInput::DisplayChanged {
                scale_factor: 1.,
                physical_size: later
            }),
            RetainedEvent::Input(RetainedInput::Resized(later)),
        ]
    );
}

#[test]
fn lifecycle_and_focus_events_reach_the_consumer_without_a_window() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut consumer = Consumer(events.clone());
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut session = Session::new(host, &mut consumer);
    session.input(RetainedInput::Key {
        key: "w".into(),
        logical: crate::LogicalKey::Character("w".into()),
        physical: crate::KeyCode::KeyW.into(),
        pressed: true,
        repeat: false,
    });
    session.event(&WindowEvent::Focused(false), None);
    session.surface_size([0, 0]);
    assert!(session.host.view().unwrap().is_none());
    session.surface_size([640, 480]);
    session.input(RetainedInput::SurfaceRecreated);
    assert_eq!(session.host.size(), [640, 480]);
    let events = events.borrow();
    assert_eq!(events.len(), 9);
    assert_eq!(
        events[1],
        RetainedEvent::Input(RetainedInput::PointerCancelled)
    );
    assert_eq!(
        events[2],
        RetainedEvent::Input(RetainedInput::Key {
            key: "w".into(),
            logical: crate::LogicalKey::Character("w".into()),
            physical: crate::KeyCode::KeyW.into(),
            pressed: false,
            repeat: false,
        })
    );
    assert_eq!(
        events[3],
        RetainedEvent::Input(RetainedInput::Focused(false))
    );
    assert_eq!(
        events[4..8],
        [resize_events([0, 0]), resize_events([640, 480])].concat()
    );
    assert_eq!(
        events[8],
        RetainedEvent::Input(RetainedInput::SurfaceRecreated)
    );
}

#[test]
fn input_callback_error_is_available_without_a_redraw() {
    struct Failing;
    impl RetainedDriver for Failing {
        fn update(&mut self, _host: &mut RetainedHost, _tick: &RetainedTick) -> Result<(), String> {
            Ok(())
        }
        fn event(
            &mut self,
            _host: &mut crate::RetainedEventHost<'_>,
            event: &RetainedEvent,
        ) -> Result<(), String> {
            if matches!(event, RetainedEvent::Shutdown) {
                return Ok(());
            }
            Err("input failure".into())
        }
    }
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = Failing;
    let mut session = Session::new(host, &mut driver);
    session.surface_size([0, 0]);
    assert!(
        matches!(session.take_failure(), Some(ViewerError::Driver(error)) if error == "input failure")
    );
}

#[test]
fn refused_settings_report_once_without_submitting_or_stalling_the_next_tick() {
    use worldrunner_render_gpu::{
        census::{MemoryRefusal, ResourceClass},
        configuration::ConfigurationError,
    };

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = Consumer(events.clone());
    let mut host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    host.request_capture(0).unwrap();
    let mut session = Session::new(host, &mut driver);
    session.tick().unwrap();
    let refused = || {
        ViewerError::Configuration(ConfigurationError::Memory(MemoryRefusal {
            owner: "settings test".into(),
            class: ResourceClass::RenderTarget,
            bytes: 269_247_480,
            free: 268_615_936,
            cause: None,
        }))
    };
    session.host.refused_settings = Some(RefusedSettings::of(&session.host, 7));
    assert!(session.frame_output(Err(refused())).unwrap().is_none());
    assert!(!session.pending);
    assert_eq!(session.frame, 0);
    assert!(session.host.statistics().is_none());
    assert_eq!(session.host.render.captures.waiting.len(), 1);
    session.tick().unwrap();
    assert!(session.pending);
    assert!(matches!(
        session.frame_output(Err(refused())),
        Err(ViewerError::Configuration(ConfigurationError::Memory(_)))
    ));
    assert!(matches!(
        session.frame_output(Ok(Some(FrameOutput::Offscreen))),
        Ok(Some(FrameOutput::Offscreen))
    ));
    assert_eq!(
        *events.borrow(),
        [RetainedEvent::SettingsRefused {
            generation: 7,
            required: 269_247_480,
            available: 268_615_936,
        }]
    );
}

#[test]
fn shutdown_delivers_cancellation_for_waiting_and_dispatched_requests() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = Consumer(events.clone());
    let mut host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let first = host.request_capture(0).unwrap();
    host.apply(crate::RetainedUpdate::Camera {
        convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        pose: crate::tests::options().pose,
        lens: crate::tests::options().camera,
    })
    .unwrap();
    let second = host.request_capture(1).unwrap();
    host.render.captures.waiting.pop_front();
    let mut session = Session::new(host, &mut driver);
    session.shutdown().unwrap();
    session.shutdown().unwrap();
    let events = events.borrow();
    assert_eq!(events.len(), 3);
    assert_eq!(events[2], RetainedEvent::Shutdown);
    for (event, id, generation) in [(&events[0], first, 0), (&events[1], second, 1)] {
        assert_eq!(
            *event,
            RetainedEvent::Capture {
                id,
                generation,
                outcome: crate::RetainedCaptureOutcome::Cancelled,
            }
        );
    }
}

fn resize_events(physical_size: [u32; 2]) -> Vec<RetainedEvent> {
    vec![
        RetainedEvent::Input(RetainedInput::DisplayChanged {
            scale_factor: 1.,
            physical_size,
        }),
        RetainedEvent::Input(RetainedInput::Resized(physical_size)),
    ]
}
