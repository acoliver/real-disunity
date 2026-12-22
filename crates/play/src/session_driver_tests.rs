
    use super::*;
    use crate::retained_driver::ui_tests::fixture_turn;
    use crate::session_e2e_tests::{prepared, window};
    use crate::session_protocol::SessionCommand;
    use std::sync::mpsc;

    #[test]
    fn cancelling_a_claimed_capture_replies_once_and_releases_the_next_command() {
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

    #[test]
    fn outstanding_frame_is_polled_until_viewer_requests_a_redraw() {
        assert_eq!(session_action(true, false), SessionAction::Poll);
        assert_eq!(session_action(true, true), SessionAction::Retry);
    }

    #[test]
    fn a_presented_submission_allows_a_new_update() {
        assert_eq!(session_action(false, true), SessionAction::Update);
        assert_eq!(session_action(false, false), SessionAction::Update);
        let fence = PresentationFence::default();
        fence.mark_submitted();
        assert_eq!(
            session_action(fence.is_outstanding(), false),
            SessionAction::Poll
        );
        fence.mark_presented();
        assert_eq!(
            session_action(fence.is_outstanding(), false),
            SessionAction::Update
        );
    }

    #[test]
    fn undrawn_retry_keeps_the_fence_until_a_delayed_presentation() {
        let fence = PresentationFence::default();
        fence.mark_submitted();
        assert_eq!(
            session_action(fence.is_outstanding(), true),
            SessionAction::Retry
        );
        assert!(fence.is_outstanding());
        assert_eq!(
            session_action(fence.is_outstanding(), false),
            SessionAction::Poll
        );
        fence.mark_presented();
        assert_eq!(
            session_action(fence.is_outstanding(), false),
            SessionAction::Update
        );
    }

    #[test]
    fn fence_clone_shares_the_outstanding_flag() {
        let fence = PresentationFence::default();
        let shared = fence.clone();
        fence.mark_submitted();
        assert!(shared.is_outstanding());
        shared.mark_presented();
        assert!(!fence.is_outstanding());
    }

    #[test]
    fn watchdog_expires_at_the_exact_limit() {
        assert!(!session_timed_out(Duration::from_secs(299)));
        assert!(session_timed_out(Duration::from_mins(5)));
    }

    #[test]
    fn held_frames_count_as_progress_only_without_a_waited_generation() {
        assert!(frame_is_progress(true, false));
        // A held frame on an unchanged scene still submitted a frame.
        assert!(frame_is_progress(true, false));
        // A held frame waiting on an unpresented generation does not reset
        // the watchdog, so a stuck preparation still expires.
        assert!(!frame_is_progress(true, true));
        assert!(!frame_is_progress(false, false));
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
