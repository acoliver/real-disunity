use super::*;
use crate::cpu_profile::CpuProfile;
use std::{cell::RefCell, rc::Rc};
use worldrunner_render_gpu::{configuration::ConfigurationError, flight::FrameAdmission};

struct Driver(u64);

impl RetainedDriver for Driver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        self.0 += 1;
        CpuProfile::start_update(self.0);
        if self.0 == 1 {
            drop(CpuProfile::budget_recovery().unwrap());
        }
        Ok(())
    }

    fn event(
        &mut self,
        _: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if matches!(event, RetainedEvent::RenderedOffscreen { .. }) {
            CpuProfile::complete_update();
        }
        Ok(())
    }
}

fn refuse(session: &mut Session<'_>) {
    use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass};
    session.host.refused_settings = Some(RefusedSettings::of(&session.host, 7));
    let census = MemoryCensus::new();
    census.set_capacity(9);
    let refusal = census
        .admits(ResourceClass::Mesh, "settings test", 10)
        .unwrap_err();
    let error = ViewerError::Configuration(ConfigurationError::Memory(refusal));
    assert!(session.frame_output(Err(error)).unwrap().is_none());
    assert!(!session.pending);
    assert_eq!(session.frame, 0);
}

fn submit(session: &mut Session<'_>) {
    assert!(matches!(
        session.frame_output(Ok(Some(FrameOutput::Offscreen))),
        Ok(Some(FrameOutput::Offscreen))
    ));
    session
        .notify(&RetainedEvent::RenderedOffscreen {
            frame: session.frame,
        })
        .unwrap();
}

#[test]
fn device_allocation_refusal_is_not_reported_as_a_settings_refusal() {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = Driver(0);
    let mut session = Session::new(host, &mut driver);
    session.host.refused_settings = Some(RefusedSettings::of(&session.host, 7));
    let refusal = MemoryRefusal {
        owner: "settings test".into(),
        class: ResourceClass::Mesh,
        bytes: 10,
        free: 9,
        cause: Some(
            worldrunner_render_gpu::configuration::DriverAllocationError::Internal(
                "device lost".into(),
            ),
        ),
    };
    let error = ViewerError::Configuration(ConfigurationError::Memory(refusal));
    assert!(matches!(
        session.frame_output(Err(error)),
        Err(ViewerError::Configuration(_))
    ));
    session.host.refused_settings = Some(RefusedSettings::of(&session.host, 8));
    let refusal = MemoryRefusal {
        owner: "draw test".into(),
        class: ResourceClass::Mesh,
        bytes: 10,
        free: 9,
        cause: Some(
            worldrunner_render_gpu::configuration::DriverAllocationError::Internal(
                "device lost".into(),
            ),
        ),
    };
    let error = ViewerError::Draw(worldrunner_render_scene::draw::DrawError::Memory(refusal));
    assert!(matches!(
        session.frame_output(Err(error)),
        Err(ViewerError::Draw(_))
    ));
}

#[test]
fn refusal_discards_both_old_statuses_before_the_next_submission() {
    let updates = Rc::new(RefCell::new(Vec::new()));
    let output = Rc::clone(&updates);
    let _profile = CpuProfile::begin_updates(move |update| {
        let details: Vec<_> = update
            .rows
            .iter()
            .filter_map(|row| row.detail.clone())
            .collect();
        output.borrow_mut().push((update.frame, details));
    })
    .unwrap();
    CpuProfile::start_updates();
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = Driver(0);
    let mut session = Session::new(host, &mut driver);
    let flight = FrameAdmission::new(2).unwrap();
    CpuProfile::with_tick(&flight, || session.tick()).unwrap();
    refuse(&mut session);
    assert!(updates.borrow().is_empty());
    CpuProfile::with_tick(&flight, || session.tick()).unwrap();
    submit(&mut session);
    assert_eq!(
        *updates.borrow(),
        [(2, vec!["prior_submission=none_pending".to_owned()])]
    );
}

#[test]
fn refusal_abandons_the_gap_even_if_a_later_capture_completes() {
    let _profile = CpuProfile::begin_updates(|_| panic!("refused frame emitted")).unwrap();
    CpuProfile::start_updates();
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = Driver(0);
    let mut session = Session::new(host, &mut driver);
    CpuProfile::with_tick(&FrameAdmission::new(2).unwrap(), || session.tick()).unwrap();
    refuse(&mut session);
    CpuProfile::complete_update();
}

#[test]
fn backpressure_keeps_both_statuses_until_submission() {
    let frames = Rc::new(RefCell::new(Vec::new()));
    let output = Rc::clone(&frames);
    let _profile = CpuProfile::begin_updates(move |update| {
        let statuses: Vec<_> = update
            .rows
            .iter()
            .filter_map(|row| row.detail.as_deref())
            .collect();
        assert_eq!(
            statuses,
            [
                "budget_submission=none_pending",
                "prior_submission=none_pending"
            ]
        );
        output.borrow_mut().push(update.frame);
    })
    .unwrap();
    CpuProfile::start_updates();
    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = Driver(0);
    let mut session = Session::new(host, &mut driver);
    CpuProfile::with_tick(&FrameAdmission::new(2).unwrap(), || session.tick()).unwrap();
    assert!(session.frame_output(Ok(None)).unwrap().is_none());
    assert!(session.pending && frames.borrow().is_empty());
    submit(&mut session);
    assert_eq!(*frames.borrow(), [1]);
}

#[derive(Default)]
struct RemoteDriver(Rc<RefCell<Vec<RetainedEvent>>>);

impl RetainedDriver for RemoteDriver {
    fn update(&mut self, _: &mut RetainedHost, _: &RetainedTick) -> Result<(), String> {
        Ok(())
    }

    fn event(
        &mut self,
        _: &mut crate::RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        self.0.borrow_mut().push(event.clone());
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn capture_remote_frame(
    run: &mut crate::WindowlessRetained<'_>,
    events: &RefCell<Vec<RetainedEvent>>,
) -> worldrunner_render_scene::offscreen::RgbaImage {
    use crate::RetainedCaptureOutcome;
    let generation = run.host().ready_generation();
    let request = run.host_mut().request_capture(generation).unwrap();
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    assert!(run.frame_settled().unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        run.poll_settled().unwrap();
        let capture = events.borrow().iter().find_map(|event| match event {
            RetainedEvent::Capture {
                id,
                generation: actual_generation,
                outcome,
            } if *id == request => {
                assert_eq!(*actual_generation, generation);
                match outcome {
                    RetainedCaptureOutcome::Completed { image, .. } => Some(image.clone()),
                    RetainedCaptureOutcome::Cancelled => {
                        panic!("capture request {request} was cancelled")
                    }
                    RetainedCaptureOutcome::RecipeCompleted { .. } => {
                        panic!("capture request {request} returned recipe output")
                    }
                }
            }
            _ => None,
        });
        if let Some(image) = capture {
            return image;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "capture request {request} did not complete"
        );
        std::thread::yield_now();
    }
}

#[cfg(target_os = "linux")]
fn assert_real_refusal(
    run: &crate::WindowlessRetained<'_>,
    events: &RefCell<Vec<RetainedEvent>>,
    generation: u64,
    free: u64,
    old_effects: &worldrunner_render_plan::SceneEffects,
) {
    let refusals: Vec<_> = events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            RetainedEvent::SettingsRefused {
                generation,
                required,
                available,
            } => Some((*generation, *required, *available)),
            _ => None,
        })
        .collect();
    assert_eq!(refusals.len(), 1, "exactly one settings refusal is emitted");
    assert_eq!(refusals[0].0, generation);
    assert!(refusals[0].1 > refusals[0].2);
    assert_eq!(refusals[0].2, free);
    assert_eq!(run.host().scene().effects(), Some(old_effects));
}

#[cfg(target_os = "linux")]
fn accept_later_settings(
    run: &mut crate::WindowlessRetained<'_>,
    events: &RefCell<Vec<RetainedEvent>>,
    total: u64,
    old_effects: worldrunner_render_plan::SceneEffects,
) {
    use crate::RetainedUpdate;
    run.with_renderer(move |renderer| {
        renderer
            .census_for_test()
            .set_capacity(total + 64 * 1024 * 1024);
    });
    let accepted_effects = old_effects.with_mesh_alpha(true);
    let previous_generation = run.host().ready_generation();
    let (entered, wait_for_entry) = std::sync::mpsc::sync_channel(1);
    let (release, wait_for_release) = std::sync::mpsc::sync_channel(1);
    run.host_mut().preparation_hook = Some(Box::new(move || {
        entered.send(()).unwrap();
        wait_for_release
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("old frame did not draw while settings preparation was held");
    }));
    run.host_mut()
        .apply(RetainedUpdate::Settings(Box::new(accepted_effects.clone())))
        .unwrap();
    let generation = run.host().accepted_generation();
    wait_for_entry
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("settings preparation worker did not reach its hold");
    assert_ne!(generation, previous_generation);
    run.with_renderer(|renderer| renderer.drain()).unwrap();
    assert!(run.frame_settled().unwrap());
    assert_eq!(run.host().ready_generation(), previous_generation);
    release.send(()).unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while run.host().ready_generation() != generation {
        run.with_renderer(|renderer| renderer.drain()).unwrap();
        assert!(run.frame_settled().unwrap());
        assert!(
            std::time::Instant::now() < deadline,
            "accepted settings generation {generation} did not become ready"
        );
        std::thread::yield_now();
    }
    assert_eq!(run.host().ready_generation(), generation);
    let image = capture_remote_frame(run, events);
    assert_eq!((image.viewport.width, image.viewport.height), (64, 64));
    assert_eq!(run.host().scene().effects(), Some(&accepted_effects));
    assert_eq!(
        events
            .borrow()
            .iter()
            .filter(|event| matches!(event, RetainedEvent::SettingsRefused { .. }))
            .count(),
        1
    );
}

#[cfg(target_os = "linux")]
#[test]
fn renderer_settings_refusal_preserves_the_last_frame_and_accepts_a_later_change() {
    use crate::{RenderClock, RetainedUpdate};
    use std::time::Duration;

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = RemoteDriver(Rc::clone(&events));
    let scene =
        crate::renderer::retained_tests::resource_budget::reflection_source_with_unused_blend();
    let host = RetainedHost::new(
        scene,
        crate::ViewerOptions {
            size: [64, 64],
            render_clock: RenderClock::Fixed(Duration::ZERO),
            ..crate::tests::options()
        },
    )
    .unwrap();
    let mut run = host.windowless(&mut driver, None).unwrap();
    let baseline = capture_remote_frame(&mut run, &events);
    let (total, free) = run.with_renderer(|renderer| {
        let census = renderer.census_for_test();
        let total = u64::try_from(census.snapshot().total()).unwrap();
        census.set_capacity(total);
        (total, census.free().unwrap())
    });
    assert_eq!(free, 0);

    let old_effects = run.host().scene().effects().unwrap().clone();
    run.host_mut()
        .apply(RetainedUpdate::Settings(Box::new(
            old_effects.clone().with_mesh_alpha(true),
        )))
        .unwrap();
    let generation = run.host().accepted_generation();
    let refusing_tick = (0..8).find_map(|_| {
        let advanced = run.frame_settled().unwrap();
        events
            .borrow()
            .iter()
            .any(|event| matches!(event, RetainedEvent::SettingsRefused { .. }))
            .then_some(advanced)
    });
    let refusing_tick = refusing_tick.unwrap_or_else(|| panic!("settings refusal did not arrive"));
    assert!(!refusing_tick, "refusal tick advanced the frame");
    assert_real_refusal(&run, &events, generation, free, &old_effects);
    assert!(
        capture_remote_frame(&mut run, &events) == baseline,
        "refused settings changed the last frame"
    );
    accept_later_settings(&mut run, &events, total, old_effects);
}

#[test]
fn shadow_depth_device_failure_remains_fatal_with_a_settings_refusal_pending() {
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    use worldrunner_render_scene::shadows::ShadowError;

    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = Driver(0);
    let mut session = Session::new(host, &mut driver);
    session.host.refused_settings = Some(RefusedSettings::of(&session.host, 7));
    let refusal = MemoryRefusal {
        owner: "directional shadow depth".into(),
        class: ResourceClass::ShadowMap,
        bytes: 10,
        free: 9,
        cause: Some(
            worldrunner_render_gpu::configuration::DriverAllocationError::Internal(
                "device lost".into(),
            ),
        ),
    };
    let error = ViewerError::Shadow(ShadowError::DepthMap(refusal.into()));
    assert_eq!(error.capacity_refusal(), None);
    assert!(matches!(
        session.frame_output(Err(error)),
        Err(ViewerError::Shadow(ShadowError::DepthMap(_)))
    ));
}

#[test]
fn allocation_refusal_restores_settings_and_notifies_the_driver() {
    use crate::RetainedUpdate;
    use worldrunner_render_gpu::census::{MemoryRefusal, ResourceClass};
    use worldrunner_render_post::PostError;

    let scene =
        crate::renderer::retained_tests::resource_budget::reflection_source_with_unused_blend();
    let previous = scene.effects().unwrap().clone();
    let changed = previous.clone().with_mesh_alpha(true);
    let mut host = RetainedHost::new(scene, crate::tests::options()).unwrap();
    host.apply(RetainedUpdate::Settings(Box::new(changed.clone())))
        .unwrap();
    let generation = host.accepted_generation();
    assert_eq!(host.scene().effects(), Some(&changed));
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut driver = RemoteDriver(Rc::clone(&events));
    let mut session = Session::new(host, &mut driver);
    session.pending = true;
    let error = ViewerError::Configuration(ConfigurationError::Allocation(PostError::Memory(
        MemoryRefusal {
            owner: "settings allocation".into(),
            class: ResourceClass::RenderTarget,
            bytes: 16,
            free: 8,
            cause: None,
        },
    )));
    assert!(session.host.reject_settings(&error));
    assert!(session.frame_output(Err(error)).unwrap().is_none());
    assert!(!session.pending);
    assert_eq!(session.host.scene().effects(), Some(&previous));
    assert_eq!(session.host.preparations_in_flight(), 0);
    assert_eq!(
        *events.borrow(),
        [RetainedEvent::SettingsRefused {
            generation,
            required: 16,
            available: 8,
        }]
    );
    session
        .host
        .apply(RetainedUpdate::Settings(Box::new(changed.clone())))
        .unwrap();
    session.host.publish_front();
    assert_eq!(session.host.scene().effects(), Some(&changed));
    assert_eq!(
        session.host.ready_generation(),
        session.host.accepted_generation()
    );
}

#[test]
fn non_memory_shadow_error_reaches_the_session_caller() {
    use worldrunner_render_scene::shadows::ShadowError;

    let host = RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    let mut driver = Driver(0);
    let mut session = Session::new(host, &mut driver);
    session.host.refused_settings = Some(RefusedSettings::of(&session.host, 13));
    let error = ViewerError::Shadow(ShadowError::InvalidSettings);

    assert!(matches!(
        session.frame_output(Err(error)),
        Err(ViewerError::Shadow(ShadowError::InvalidSettings))
    ));
    assert!(!session.pending);
}
