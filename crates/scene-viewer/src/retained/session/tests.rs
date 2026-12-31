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

struct CancellationDriver {
    reject: bool,
    events: Vec<RetainedEvent>,
    during: Option<Result<u64, crate::CaptureRequestError>>,
}

impl RetainedDriver for CancellationDriver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        panic!("cancellation does not require a frame");
    }

    fn event(
        &mut self,
        host: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        self.events.push(event.clone());
        if matches!(event, RetainedEvent::Capture { generation: 1, .. }) {
            // Probe admission on the underlying host while the driver holds this slot.
            self.during = Some(host.host.request_capture(0));
            if self.reject {
                return Err("capture failed".into());
            }
        }
        Ok(())
    }
}

#[test]
fn cancellation_holds_its_slot_until_the_driver_returns() {
    check_cancellation(false);
}

#[test]
fn cancellation_releases_its_slot_after_a_driver_error() {
    check_cancellation(true);
}

fn check_cancellation(reject: bool) {
    use crate::{CaptureJitter, CaptureOutput, CaptureRequestError, RetainedCaptureRecipe};
    use worldrunner_render_gpu::configuration::ConfigurationError;

    let scene = crate::renderer::retained_tests::source();
    let settings = scene.effects().unwrap().clone();
    let mut options = crate::tests::options();
    options.size = [2048, 2048];
    let mut host = RetainedHost::new(scene, options)
        .unwrap()
        .with_capture_limit(2)
        .unwrap();
    host.apply(crate::RetainedUpdate::Settings(Box::new(settings)))
        .unwrap();
    let recipe = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::LinearHdr],
        u64::MAX,
    )
    .unwrap();
    let id = host.request_capture_recipe(1, recipe.clone()).unwrap();
    assert!(matches!(
        host.request_capture_recipe(1, recipe.clone()),
        Err(CaptureRequestError::RecipeBudget { .. })
    ));
    let mut driver = CancellationDriver {
        reject,
        events: Vec::new(),
        during: None,
    };
    let mut session = Session::new(host, &mut driver);
    let refusal = ViewerError::Configuration(ConfigurationError::Budget {
        required: 101,
        budget: 100,
    });
    assert!(session.host.reject_settings(&refusal));
    assert!(session.frame_output(Err(refusal)).unwrap().is_none());
    assert_eq!(session.host.ready_generation(), 0);
    // Cancellation has no image. Its bytes are free, but both slots are still occupied.
    assert_eq!(session.host.request_capture_recipe(0, recipe), Ok(id + 1));
    let full = Err(CaptureRequestError::BackPressure { limit: 2 });
    assert_eq!(session.host.request_capture(0), full);
    let result = session.notifications();
    if reject {
        assert!(matches!(result, Err(ViewerError::Driver(e)) if e == "capture failed"));
    } else {
        result.unwrap();
    }
    let after = session.host.request_capture(0);
    session.shutdown().unwrap();
    session.shutdown().unwrap();
    drop(session);
    assert_eq!(driver.during, Some(full));
    assert_eq!(after, Ok(id + 2));
    assert_recipe_cancellations(&driver.events, id);
}

fn assert_recipe_cancellations(events: &[RetainedEvent], id: u64) {
    let cancelled = |id, generation| RetainedEvent::Capture {
        id,
        generation,
        outcome: crate::RetainedCaptureOutcome::Cancelled,
    };
    assert_eq!(
        events,
        [
            RetainedEvent::SettingsRefused {
                generation: 1,
                required: 101,
                available: 100
            },
            cancelled(id, 1),
            cancelled(id + 1, 0),
            cancelled(id + 2, 0),
            RetainedEvent::Shutdown,
        ]
    );
}

#[test]
fn suspended_settings_cancellation_frees_only_the_refused_recipe() {
    use crate::{CaptureJitter, CaptureOutput, CaptureRequestError, RetainedCaptureRecipe};
    use worldrunner_render_gpu::configuration::ConfigurationError;

    let scene = crate::renderer::retained_tests::source();
    let settings = scene.effects().unwrap().clone();
    let mut options = crate::tests::options();
    options.size = [32, 32];
    options.capture_pool = crate::CapturePoolPolicy::Fixed(40_960);
    let mut host = RetainedHost::new(scene, options).unwrap();
    let _ = host.input(RetainedInput::Resized([0, 32]));
    let recipe = RetainedCaptureRecipe::new(
        1,
        1,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::Srgb8],
        20_480,
    )
    .unwrap();
    let full = Err(CaptureRequestError::RecipeBudget {
        required: 61_440,
        limit: 40_960,
    });
    assert_eq!(host.request_capture_recipe(0, recipe.clone()), Ok(0));
    host.apply(crate::RetainedUpdate::Settings(Box::new(settings)))
        .unwrap();
    assert_eq!(host.request_capture_recipe(1, recipe.clone()), Ok(1));
    assert_eq!(host.request_capture_recipe(1, recipe.clone()), full);

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = Consumer(events.clone());
    let mut session = Session::new(host, &mut driver);
    let refusal = ViewerError::Configuration(ConfigurationError::Budget {
        required: 101,
        budget: 100,
    });
    assert!(session.host.reject_settings(&refusal));
    assert!(session.frame_output(Err(refusal)).unwrap().is_none());
    // Before the callback, precisely one reservation should be available again.
    assert_eq!(
        session.host.request_capture_recipe(0, recipe.clone()),
        Ok(2)
    );
    assert_eq!(session.host.request_capture_recipe(0, recipe.clone()), full);
    session.notifications().unwrap();
    assert_eq!(session.host.request_capture_recipe(0, recipe), full);
    assert!(session.host.view().unwrap().is_none());
    assert_eq!(events.borrow().len(), 2);
    session.shutdown().unwrap();
    drop(session);
    assert_suspended_cancellations(&events.borrow());
}

fn assert_suspended_cancellations(events: &[RetainedEvent]) {
    let cancelled = |id, generation| RetainedEvent::Capture {
        id,
        generation,
        outcome: crate::RetainedCaptureOutcome::Cancelled,
    };
    assert_eq!(
        events,
        [
            RetainedEvent::SettingsRefused {
                generation: 1,
                required: 101,
                available: 100
            },
            cancelled(1, 1),
            cancelled(0, 0),
            cancelled(2, 0),
            RetainedEvent::Shutdown,
        ]
    );
}
