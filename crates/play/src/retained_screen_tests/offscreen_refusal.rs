//! A final offscreen refusal leaves the last accepted presentation and queued offer intact.

use super::{step_frame, window};
use crate::offscreen::tests::viewer_refusal::{
    BASELINE, BLOCK, NEXT, Packet, Pair, REFUSED_SECOND, assert_pair, inspect_pending, noop_player,
    offer, second_offset,
};
use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};
use crate::retained_driver::{
    FIRST_COVERAGE_TEXTURE, PlayError, PlayerRetainedDriver, RetainedHost, SceneLighting,
    SceneTables, viewer_options,
};
use std::{path::Path, sync::Arc};
use worldrunner_render_program::unity::offscreen::OffscreenError;
use worldrunner_scene_viewer::{OffscreenOutcome, OffscreenReceipt};

#[test]
fn offscreen_refusal_preserves_the_queued_pair_and_recovers_on_explicit_advance() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = driver_and_viewer();
    let refused = seed_and_refuse(&mut viewer, &mut driver);
    let scene = driver.accepted_base.as_ref().unwrap();
    let accepted = Arc::clone(scene.plan());
    let rows = Arc::clone(scene.objects_for_test());

    advance_valid_pair(&mut viewer, &mut driver, &refused, 2);
    let recovered = driver.accepted_base.as_ref().unwrap();
    assert!(!Arc::ptr_eq(&accepted, recovered.plan()));
    assert!(!Arc::ptr_eq(&rows, recovered.objects_for_test()));
    assert_ne!(
        recovered.plan().quads,
        accepted.quads,
        "the moved sprite changes the presentation by value"
    );
    assert_matches_fresh(&mut driver);
}

#[test]
fn idle_advance_after_refusal_accepts_the_scene_and_keeps_the_queued_pair() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = driver_and_viewer();
    let refused = seed_and_refuse(&mut viewer, &mut driver);
    let scene = driver.accepted_base.as_ref().unwrap();
    let accepted = Arc::clone(scene.plan());
    let rows = Arc::clone(scene.objects_for_test());

    // Leave the drained pair installed without recording another draw.
    let (frames, work) = frame_counts(&driver);
    step_frame(&mut viewer, &mut driver, 2).expect("an idle Advance after refusal succeeds");
    assert_eq!(frame_counts(&driver), (frames + 1, work));
    assert_single_refusal(&driver, &refused.error);
    assert!(matches!(
        refused.earlier.outcome(),
        OffscreenOutcome::Pending
    ));
    let queued = viewer
        .queued_offscreen_for_test()
        .expect("the seed stays queued");
    assert_eq!(inspect_pending(queued), refused.baseline);

    let moved = driver.accepted_base.as_ref().unwrap();
    assert!(!Arc::ptr_eq(&accepted, moved.plan()));
    assert!(!Arc::ptr_eq(&rows, moved.objects_for_test()));
    assert_ne!(moved.plan().quads, accepted.quads);
    let moved_plan = Arc::clone(moved.plan());
    let moved_rows = Arc::clone(moved.objects_for_test());

    advance_valid_pair(&mut viewer, &mut driver, &refused, 3);
    let recovered = driver.accepted_base.as_ref().unwrap();
    assert!(Arc::ptr_eq(&moved_plan, recovered.plan()));
    assert!(Arc::ptr_eq(&moved_rows, recovered.objects_for_test()));
    assert_matches_fresh(&mut driver);
}

struct Refusal {
    earlier: OffscreenReceipt,
    baseline: Packet,
    offset: u64,
    error: String,
}

fn seed_and_refuse(viewer: &mut RetainedHost, driver: &mut PlayerRetainedDriver) -> Refusal {
    advance_idle(viewer, driver);
    let scene = driver.accepted_base.as_ref().unwrap();
    let accepted = Arc::clone(scene.plan());
    let rows = Arc::clone(scene.objects_for_test());

    let offset = second_offset(&driver.gpu);
    let budget = offset + BLOCK;
    driver
        .gpu
        .test_offscreen()
        .set_constants_total_limit(budget);
    let mut pair = Pair::new(BASELINE);
    let seed = offer(&driver.gpu, &mut pair);
    let baseline = inspect_pending(&seed);
    assert_pair(&baseline.commands, BASELINE, offset);
    let earlier = viewer.offer_program_entries(seed);
    assert!(matches!(earlier.outcome(), OffscreenOutcome::Pending));

    let seeded = frame_counts(driver);
    let error = refuse_edited_pair(viewer, driver, pair, budget);
    let retained = driver.accepted_base.as_ref().unwrap();
    assert!(Arc::ptr_eq(&accepted, retained.plan()));
    assert!(Arc::ptr_eq(&rows, retained.objects_for_test()));
    assert!(matches!(earlier.outcome(), OffscreenOutcome::Pending));

    let refused = frame_counts(driver);
    assert_eq!(refused, (seeded.0 + 1, seeded.1 + 1));
    assert_single_refusal(driver, &error);

    Refusal {
        earlier,
        baseline,
        offset,
        error,
    }
}

fn advance_valid_pair(
    viewer: &mut RetainedHost,
    driver: &mut PlayerRetainedDriver,
    refused: &Refusal,
    frame: u64,
) {
    let (frames, work) = frame_counts(driver);
    driver
        .gpu
        .test_offscreen()
        .set_constants_total_limit(refused.offset + BLOCK);
    let pair = driver.test_frame_input.as_mut().unwrap();
    pair.set_second(NEXT[1]);
    pair.record();
    step_frame(viewer, driver, frame).expect("the final refusal was consumed by step 1");
    assert!(matches!(
        refused.earlier.outcome(),
        OffscreenOutcome::Replaced
    ));
    assert_eq!(frame_counts(driver), (frames + 1, work + 1));
    assert_single_refusal(driver, &refused.error);
    assert_eq!(
        driver.gpu.test_offscreen().authority().submitted_serial(),
        0
    );
    assert_packet_matches_cold(viewer, refused.offset);
}

fn assert_matches_fresh(driver: &mut PlayerRetainedDriver) {
    let recovered = driver.accepted_base.as_ref().unwrap();
    // The fresh export may invalidate prepared tokens. Leave it until after the last Advance.
    let fresh = driver
        .host
        .export_presentation(driver.size, FIRST_COVERAGE_TEXTURE)
        .unwrap();
    assert_eq!(recovered.plan().as_ref(), &fresh);
    assert_eq!(
        recovered.objects_for_test().as_ref(),
        &driver.host.mesh_objects().unwrap()
    );
}

fn advance_idle(viewer: &mut RetainedHost, driver: &mut PlayerRetainedDriver) {
    let before = frame_counts(driver);
    step_frame(viewer, driver, 0).expect("an idle Advance succeeds");
    assert_eq!(frame_counts(driver), (before.0 + 1, before.1));
    assert!(driver.gpu.report().errors.is_empty());
    assert_eq!(driver.gpu.report().refused_works, 0);
    assert!(viewer.queued_offscreen_for_test().is_none());
}

fn refuse_edited_pair(
    viewer: &mut RetainedHost,
    driver: &mut PlayerRetainedDriver,
    mut pair: Pair,
    budget: u64,
) -> String {
    // Move a fixture sprite so the refused candidate differs at the same export scope.
    let sprite = driver
        .host
        .export_objects()
        .unwrap()
        .into_iter()
        .find(|object| object.material_slot == 1)
        .expect("the second fixture sprite");
    driver
        .host
        .set_position(sprite.object, [11., 2., 3.])
        .unwrap();
    driver.gpu.test_offscreen().set_constants_total_limit(BLOCK);
    pair.set_second(REFUSED_SECOND);
    pair.record();
    driver.test_frame_input = Some(pair);
    let error = OffscreenError::ConstantsOverBudget {
        needed: budget,
        budget: BLOCK,
    }
    .to_string();
    let reason = format!("frame 1: frame refused by the GPU: {error}");
    match step_frame(viewer, driver, 1).expect_err("the pair exceeds the budget") {
        PlayError::Invalid(actual) => assert_eq!(actual, reason),
        other => panic!("unexpected step error: {other}"),
    }
    {
        let report = driver.gpu.report();
        let work = report.work.last().unwrap();
        assert_eq!(work.error.as_deref(), Some(error.as_str()));
        assert_eq!(work.built, 2, "both lists reached the budget check");
        assert_eq!((work.phases.refusals, work.phases.probes), (1, 0));
    }
    error
}

fn assert_packet_matches_cold(viewer: &RetainedHost, offset: u64) {
    let actual = inspect_pending(
        viewer
            .queued_offscreen_for_test()
            .expect("recovery offered work"),
    );
    let cold = noop_player();
    cold.test_offscreen()
        .set_constants_total_limit(offset + BLOCK);
    let expected = inspect_pending(&offer(&cold, &mut Pair::new(NEXT)));
    assert_eq!(actual.commands, expected.commands);
    assert_pair(&actual.commands, NEXT, offset);
    assert!(cold.report().errors.is_empty());
    assert_eq!(cold.test_offscreen().authority().submitted_serial(), 0);
}

fn frame_counts(driver: &PlayerRetainedDriver) -> (u64, u64) {
    let report = driver.gpu.report();
    (report.frames, report.frames_with_work)
}

fn assert_single_refusal(driver: &PlayerRetainedDriver, error: &str) {
    let report = driver.gpu.report();
    assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
    assert_eq!(report.errors.get(error), Some(&1));
    assert_eq!(report.refused_works, 1);
}

fn driver_and_viewer() -> (RetainedHost, PlayerRetainedDriver) {
    // Use the portable sprites for real presentation changes, without a GPU flush hook.
    let mut host = booted_fixture_host();
    let request = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../csharp/PortableFixture/lit-sprites.fixture");
    host.run_slice(&request).unwrap();
    let window = window(&[]);
    let options = viewer_options(&window);
    let (lighting, _) = SceneLighting::start(&[], options.camera).unwrap();
    let scene = SceneTables::initial_scene(lighting.effects().cloned()).unwrap();
    let viewer = RetainedHost::new(scene, options).unwrap();
    let driver = PlayerRetainedDriver::new(
        host,
        &window,
        lighting,
        noop_player(),
        &crate::GpuLaunch::default(),
    )
    .unwrap();
    (viewer, driver)
}

#[test]
fn mesh_row_counter_reports_only_reuse_of_the_accepted_allocation() {
    use crate::update_timing::Profile;

    let _turn = fixture_turn();
    let (mut viewer, mut driver) = driver_and_viewer();
    for (frame, expected) in [(0, false), (1, true), (2, false)] {
        if frame == 2 {
            let sprite = driver.host.export_objects().unwrap()[0].object;
            driver.host.set_position(sprite, [11., 2., 3.]).unwrap();
        }
        let prior = driver
            .accepted_base
            .as_ref()
            .map(|base| Arc::clone(base.objects_for_test()));
        let profile = Profile::frame_profile(frame).unwrap();
        step_frame(&mut viewer, &mut driver, frame).unwrap();
        let (rows, dropped) = profile.finish();
        assert_eq!(dropped, 0);
        let current = driver.accepted_base.as_ref().unwrap().objects_for_test();
        assert_eq!(
            prior.is_some_and(|rows| Arc::ptr_eq(&rows, current)),
            expected
        );
        let flags: Vec<_> = rows
            .iter()
            .filter(|row| row.stage == "work_counters")
            .filter_map(|row| row.detail.as_deref())
            .flat_map(str::split_whitespace)
            .filter_map(|word| word.strip_prefix("mesh_rows_reused="))
            .collect();
        assert_eq!(flags, [expected.to_string()], "frame {frame}");
    }
}
