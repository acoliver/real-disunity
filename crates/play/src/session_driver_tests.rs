use super::*;
use crate::retained_driver::ui_tests::fixture_turn;
use crate::session_e2e_tests::{prepared, queue_settings, refuse_unseen, window};
use crate::session_protocol::{SessionCommand, SessionResult};
use std::sync::mpsc;

/// Runs a windowless session through `drive_session`, the same loop
/// `play_player_windowless_session` runs, with a short watchdog limit so
/// the tests end in seconds. `feed` runs on its own thread and drives
/// the session through the command and reply channels, exactly as the
/// socket thread feeds commands in production, while this thread runs
/// the loop. Returns the loop result.
fn drive_until(
    fixture: &str,
    waiting_generation: Option<u64>,
    limit: Duration,
    feed: impl FnOnce(mpsc::Sender<SessionCommand>, mpsc::Receiver<SessionResult>) + Send + 'static,
) -> Result<(), PlayError> {
    drive_prepared(fixture, waiting_generation, limit, |_| {}, feed)
}

/// Like [`drive_until`], and calls `prepare` on the run before the loop starts.
fn drive_prepared(
    fixture: &str,
    waiting_generation: Option<u64>,
    limit: Duration,
    prepare: impl FnOnce(&mut worldrunner_scene_viewer::WindowlessRetained<'_>),
    feed: impl FnOnce(mpsc::Sender<SessionCommand>, mpsc::Receiver<SessionResult>) + Send + 'static,
) -> Result<(), PlayError> {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared(fixture);
    let (viewer, driver, shared) =
        crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let dt = Duration::from_millis(16);
    let mut session_driver = SessionDriver::new(driver, SessionScript::new(inbox, replies, dt));
    session_driver.waiting_generation = waiting_generation;
    let fence = session_driver.fence.clone();
    let progress_flag = session_driver.progress_flag.clone();
    let mut run = viewer
        .windowless(&mut session_driver, Some(shared))
        .unwrap();
    prepare(&mut run);
    let feeder = std::thread::spawn(move || feed(commands, results));
    let result = drive_session(&mut run, &fence, &progress_flag, limit);
    feeder.join().unwrap();
    result
}

fn next_reply(results: &mpsc::Receiver<SessionResult>, timeout: Duration) -> SessionResult {
    results.recv_timeout(timeout).unwrap()
}

#[test]
fn a_waiting_generation_that_never_publishes_expires_the_watchdog() {
    // Accept a generation that is never published, then hold the script on
    // it: every update retries publication but must not reset the watchdog.
    let error = drive_until(
        "session-ui.fixture",
        Some(u64::MAX),
        Duration::from_millis(400),
        |commands, _results| {
            commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("submitted no frame"), "{error}");
    assert!(error.to_string().contains("400ms"), "{error}");
}

#[test]
fn a_session_whose_frame_slots_are_all_taken_polls_until_one_is_free() {
    // Nothing else polls the device here, so without a poll from the loop no slot comes free.
    let result = drive_prepared(
        "session-ui.fixture",
        None,
        Duration::from_secs(10),
        |run| run.fill_frame_slots().unwrap(),
        |commands, results| {
            commands.send(SessionCommand::Quit).unwrap();
            // Outlasts the watchdog, so that a stuck loop reports its own error.
            let _ = results.recv_timeout(Duration::from_secs(20));
        },
    );
    result.unwrap();
}

#[test]
fn an_idle_session_keeps_running_past_the_watchdog_and_quits_normally() {
    // The watchdog starts before the first frame, so the limit must also cover a slow first frame.
    let limit = Duration::from_secs(2);
    let result = drive_until("session-ui.fixture", None, limit, |commands, results| {
        commands.send(SessionCommand::Clock).unwrap();
        let clock = next_reply(&results, Duration::from_secs(5));
        assert!(clock.error.is_none(), "{clock:?}");
        std::thread::sleep(Duration::from_secs(3));
        commands.send(SessionCommand::Quit).unwrap();
        let quit = next_reply(&results, Duration::from_secs(5));
        assert!(quit.error.is_none(), "{quit:?}");
    });
    result.unwrap();
}

#[test]
fn cancelling_a_claimed_capture_replies_once_and_releases_the_next_command() {
    use worldrunner_disunity_ffi::scheduling::{disunity_world_time_write, time_setting};

    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let (_viewer, driver, _gpu) =
        crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let dt = Duration::from_millis(16);
    let tick = RetainedTick {
        frame: 0,
        elapsed: Duration::ZERO,
        dt,
    };
    let mut driver = SessionDriver::new(driver, SessionScript::new(inbox, replies, dt));
    let cancelled = RetainedCaptureOutcome::Cancelled;
    driver.on_capture(&cancelled, &Ok(()));
    assert!(results.try_recv().is_err());
    commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    driver.session.after_presented(false);
    assert!(results.try_recv().unwrap().error.is_none());
    commands
        .send(SessionCommand::Capture {
            path: "cancelled.png".into(),
        })
        .unwrap();
    assert_eq!(driver.session.next(&tick), Turn::Held);
    driver
        .session
        .apply_pending(&mut driver.driver.host)
        .unwrap();
    driver.on_capture(&cancelled, &Ok(()));
    assert!(
        results.try_recv().is_err(),
        "an unclaimed capture cannot reply"
    );
    assert!(driver.session.claim_capture_request().is_some());
    driver.on_capture(&cancelled, &Ok(()));
    let reply = results.try_recv().expect("cancelled capture never replied");
    assert_eq!((reply.frame, reply.tick), (0, 1));
    assert!(reply.error.unwrap().contains("cancelled"));
    assert!(!driver.session.pending_capture());
    driver.on_capture(&cancelled, &Ok(()));
    assert!(results.try_recv().is_err());
    commands.send(SessionCommand::Clock).unwrap();
    assert_eq!(driver.session.next(&tick), Turn::Held);
    driver
        .session
        .apply_pending(&mut driver.driver.host)
        .unwrap();
    let clock = results.try_recv().unwrap();
    assert_eq!((clock.frame, clock.tick), (0, 1));
    assert!(clock.error.is_none());
    assert!(clock.value.unwrap()["game_time"].is_number());
    assert!(results.try_recv().is_err());

    // Loading already advanced the world. Measure each clock from the first reply
    // while the session tick stays fixed across both host advances.
    let seconds = Duration::from_secs_f64;
    let world = driver.driver.host.world_handle().unwrap();
    let observed = [(0, 1), (1, 2)].map(|(num, den)| {
        assert_eq!(
            disunity_world_time_write(world, time_setting::TIME_SCALE, num, den).code,
            0
        );
        driver.driver.host.advance(16, 1_000).unwrap();
        commands.send(SessionCommand::Clock).unwrap();
        assert_eq!(driver.session.next(&tick), Turn::Held);
        driver
            .session
            .apply_pending(&mut driver.driver.host)
            .unwrap();
        let reply = results.try_recv().unwrap();
        assert!(results.try_recv().is_err());
        assert!(reply.error.is_none(), "{reply:?}");
        assert_eq!((reply.frame, reply.tick), (0, 1));
        let value = reply.value.unwrap();
        assert_eq!(value["game_time"], reply.game_time);
        assert_eq!(value["real_time"], reply.real_time);
        assert_eq!(value["unscaled_time"], reply.unscaled_time);
        [
            seconds(reply.game_time)
                .checked_sub(seconds(clock.game_time))
                .unwrap(),
            seconds(reply.real_time)
                .checked_sub(seconds(clock.real_time))
                .unwrap(),
            seconds(reply.unscaled_time)
                .checked_sub(seconds(clock.unscaled_time))
                .unwrap(),
        ]
    });
    let ms = Duration::from_millis;
    assert_eq!(observed, [[ms(0), ms(16), ms(16)], [ms(8), ms(32), ms(32)]]);
}

#[cfg(feature = "test-support")]
#[test]
fn pending_capture_stays_unclaimed_until_a_submission_after_refusal() {
    use worldrunner_render_plan::{SceneDirection, SceneSun};
    use worldrunner_scene_viewer::RetainedUpdate;

    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let (mut viewer, inner, _gpu) =
        crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let dt = Duration::from_millis(16);
    let tick = RetainedTick {
        frame: 0,
        elapsed: Duration::ZERO,
        dt,
    };
    let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
    commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    driver.session.after_presented(false);
    assert!(results.try_recv().unwrap().error.is_none());
    let before = viewer.accepted_generation();
    let sun = SceneSun {
        direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
        irradiance_micro: 1_000_000,
    };
    let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
    viewer
        .apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    assert!(viewer.accepted_generation() > before);
    viewer.refuse_settings_for_test(&mut driver);
    assert!(viewer.statistics().is_none());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("held.png");
    commands
        .send(SessionCommand::Capture { path: path.clone() })
        .unwrap();
    for _ in 0..2 {
        driver
            .update(&mut viewer, &tick)
            .expect("capture must wait for a new submission");
        assert_eq!(driver.session.advanced(), 1);
        assert!(driver.session.pending_capture());
        assert!(!driver.driver.holding_for_capture().unwrap());
        assert!(results.try_recv().is_err());
        assert!(!path.exists());
    }
    assert_eq!(driver.session.claim_capture_request(), Some(path));
}

#[cfg(feature = "test-support")]
#[test]
fn refused_step_update_errors_instead_of_acknowledging_on_next_tick() {
    use worldrunner_render_plan::{SceneDirection, SceneSun};
    use worldrunner_scene_viewer::RetainedUpdate;

    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let (mut viewer, inner, _gpu) =
        crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let dt = Duration::from_millis(16);
    let tick = RetainedTick {
        frame: 0,
        elapsed: Duration::ZERO,
        dt,
    };
    let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
    commands.send(SessionCommand::Step { ticks: 2 }).unwrap();
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    driver.session.after_presented(false);
    assert!(results.try_recv().is_err());
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    let sun = SceneSun {
        direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
        irradiance_micro: 1_000_000,
    };
    let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
    viewer
        .apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    viewer.refuse_settings_for_test(&mut driver);
    let reply = results
        .try_recv()
        .expect("refused final update must reply through the driver");
    assert_eq!(reply.tick, 2);
    assert_eq!(
        reply.error.as_deref(),
        Some("settings refused: update discarded before presentation")
    );
    assert_eq!(driver.session.next(&tick), Turn::Held);
    assert!(results.try_recv().is_err());
    commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    driver.session.after_presented(false);
    let reply = results.try_recv().unwrap();
    assert_eq!(reply.tick, 3);
    assert!(reply.error.is_none(), "{reply:?}");
}

#[cfg(feature = "test-support")]
#[test]
fn stale_presentation_holds_the_step_until_the_generation_publishes() {
    use worldrunner_render_plan::{SceneDirection, SceneSun};
    use worldrunner_scene_viewer::RetainedUpdate;

    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let (mut viewer, inner, _gpu) =
        crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let dt = Duration::from_millis(16);
    let tick = RetainedTick {
        frame: 0,
        elapsed: Duration::ZERO,
        dt,
    };
    let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
    commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    let sun = SceneSun {
        direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
        irradiance_micro: 1_000_000,
    };
    let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
    viewer
        .apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    let generation = viewer.accepted_generation();
    assert!(generation > viewer.published_generation());
    driver.waiting_generation = Some(generation);
    driver.fence.mark_submitted();
    let mut event_host = RetainedEventHost::new(&mut viewer);
    driver
        .event(&mut event_host, &RetainedEvent::Presented { frame: 0 })
        .unwrap();
    // The stale presentation still shows the previous scene, so the
    // step must not reply, but the submission finished.
    assert!(!driver.fence.is_outstanding());
    assert!(results.try_recv().is_err());
    // The script must not advance while the generation is unpublished.
    let before = driver.session.advanced();
    driver.update(&mut viewer, &tick).unwrap();
    assert_eq!(driver.session.advanced(), before);
    assert!(results.try_recv().is_err());
    // Publish the generation, then a presentation completes the step.
    viewer.publish_next_edit_for_test();
    assert!(viewer.published_generation() >= generation);
    driver.waiting_generation = Some(generation);
    driver.fence.mark_submitted();
    let mut event_host = RetainedEventHost::new(&mut viewer);
    driver
        .event(&mut event_host, &RetainedEvent::Presented { frame: 1 })
        .unwrap();
    assert!(!driver.fence.is_outstanding());
    let reply = results.try_recv().unwrap();
    assert_eq!(reply.tick, 1);
    assert!(reply.error.is_none(), "{reply:?}");
}

#[cfg(feature = "test-support")]
#[test]
fn a_published_waited_generation_still_waits_for_its_presentation() {
    use worldrunner_render_plan::{SceneDirection, SceneSun};
    use worldrunner_scene_viewer::RetainedUpdate;

    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let (mut viewer, inner, _gpu) =
        crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let dt = Duration::from_millis(16);
    let tick = RetainedTick {
        frame: 0,
        elapsed: Duration::ZERO,
        dt,
    };
    let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
    commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    let sun = SceneSun {
        direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
        irradiance_micro: 1_000_000,
    };
    let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
    viewer
        .apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    let generation = viewer.accepted_generation();
    assert!(generation > viewer.published_generation());
    driver.waiting_generation = Some(generation);
    driver.fence.mark_submitted();
    let mut event_host = RetainedEventHost::new(&mut viewer);
    driver
        .event(&mut event_host, &RetainedEvent::Presented { frame: 0 })
        .unwrap();
    assert!(results.try_recv().is_err());
    // Publication alone does not present the generation. The next
    // update must still hold the script, not run it and reply before
    // any frame containing the change has been presented.
    viewer.publish_next_edit_for_test();
    assert!(viewer.published_generation() >= generation);
    let before = driver.session.advanced();
    driver.update(&mut viewer, &tick).unwrap();
    assert_eq!(driver.session.advanced(), before);
    assert!(results.try_recv().is_err());
    // A presentation that includes the generation completes the step.
    driver.fence.mark_submitted();
    let mut event_host = RetainedEventHost::new(&mut viewer);
    driver
        .event(&mut event_host, &RetainedEvent::Presented { frame: 1 })
        .unwrap();
    let reply = results.try_recv().unwrap();
    assert_eq!(reply.tick, 1);
    assert!(reply.error.is_none(), "{reply:?}");
}

#[cfg(feature = "test-support")]
#[test]
fn a_refusal_releases_the_waited_generation() {
    use worldrunner_render_plan::{SceneDirection, SceneSun};
    use worldrunner_scene_viewer::RetainedUpdate;

    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let (mut viewer, inner, _gpu) =
        crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let dt = Duration::from_millis(16);
    let tick = RetainedTick {
        frame: 0,
        elapsed: Duration::ZERO,
        dt,
    };
    let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
    commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    let sun = SceneSun {
        direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
        irradiance_micro: 1_000_000,
    };
    let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
    viewer
        .apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
    let generation = viewer.accepted_generation();
    assert!(generation > viewer.published_generation());
    driver.waiting_generation = Some(generation);
    driver.fence.mark_submitted();
    viewer.refuse_settings_for_test(&mut driver);
    assert_eq!(driver.waiting_generation, None);
    assert!(!driver.progress_flag.is_outstanding());
    assert!(!driver.fence.is_outstanding());
    let reply = results.try_recv().unwrap();
    assert_eq!(reply.tick, 1);
    assert_eq!(
        reply.error.as_deref(),
        Some("settings refused: update discarded before presentation")
    );
    // A later step runs and replies normally.
    commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    driver.session.after_presented(false);
    let reply = results.try_recv().unwrap();
    assert_eq!(reply.tick, 2);
    assert!(reply.error.is_none(), "{reply:?}");
}

#[test]
fn a_session_capture_of_a_refused_generation_is_asked_for_after_the_refusal() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let (mut viewer, inner, _gpu) =
        crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let dt = Duration::from_millis(16);
    let tick = RetainedTick {
        frame: 0,
        elapsed: Duration::ZERO,
        dt,
    };
    let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
    commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    driver.session.after_presented(false);
    assert!(results.try_recv().unwrap().error.is_none());
    let refusal = refuse_unseen(&mut viewer);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kept.png");
    commands.send(SessionCommand::Capture { path }).unwrap();

    driver
        .update(&mut viewer, &tick)
        .expect("the capture waits for the refusal");
    assert!(results.try_recv().is_err(), "no reply before the capture");
    assert!(!driver.driver.holding_for_capture().unwrap());

    driver
        .event(&mut RetainedEventHost::new(&mut viewer), &refusal)
        .unwrap();
    // Stands for the presentation of the restored scene.
    driver.awaiting_submission = false;
    queue_settings(&mut viewer);
    driver.update(&mut viewer, &tick).unwrap();
    assert!(driver.driver.holding_for_capture().unwrap(), "asked again");
    assert!(results.try_recv().is_err(), "no reply before the capture");
}

#[test]
fn a_session_capture_completes_on_the_restored_generation_without_another_edit() {
    let _turn = fixture_turn();
    let (prepared, _data) = prepared("session-ui.fixture");
    let (mut viewer, inner, gpu) =
        crate::retained_driver::start_driver_for_session(&prepared, &window([64, 64])).unwrap();
    let (commands, inbox) = mpsc::channel();
    let (replies, results) = mpsc::channel();
    let dt = Duration::from_millis(16);
    let tick = RetainedTick {
        frame: 0,
        elapsed: Duration::ZERO,
        dt,
    };
    let mut driver = SessionDriver::new(inner, SessionScript::new(inbox, replies, dt));
    commands.send(SessionCommand::Step { ticks: 1 }).unwrap();
    assert!(matches!(driver.session.next(&tick), Turn::Advance { .. }));
    driver.session.after_presented(false);
    assert!(results.try_recv().unwrap().error.is_none());
    let refusal = refuse_unseen(&mut viewer);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("restored.png");
    commands
        .send(SessionCommand::Capture { path: path.clone() })
        .unwrap();
    driver
        .update(&mut viewer, &tick)
        .expect("the capture waits for the first submitted frame");
    assert!(results.try_recv().is_err(), "no reply before the capture");
    driver
        .event(&mut RetainedEventHost::new(&mut viewer), &refusal)
        .unwrap();

    let mut run = viewer.windowless(&mut driver, Some(gpu)).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let reply = loop {
        run.frame_settled().unwrap();
        run.poll_settled().unwrap();
        if let Ok(reply) = results.try_recv() {
            break reply;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the capture never completed"
        );
    };
    assert!(reply.error.is_none(), "{reply:?}");
    assert!(path.is_file(), "the capture was not written");
    for _ in 0..3 {
        run.frame_settled().unwrap();
        run.poll_settled().unwrap();
    }
    run.shutdown().unwrap();
    assert!(results.try_recv().is_err(), "the capture replied twice");
}
