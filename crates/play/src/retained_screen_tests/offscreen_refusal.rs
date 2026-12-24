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
    let (mut viewer, mut driver) = driver_and_viewer("lit-sprites.fixture");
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
    let (mut viewer, mut driver) = driver_and_viewer("lit-sprites.fixture");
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

#[test]
fn typed_mesh_recovers_on_the_next_valid_pair() {
    check_mesh_recovery(false);
}

#[test]
fn typed_mesh_recovers_on_idle_then_shares_the_accepted_rows() {
    check_mesh_recovery(true);
}

fn check_mesh_recovery(idle: bool) {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = driver_and_viewer("next-take.fixture");
    let refused = seed_and_refuse(&mut viewer, &mut driver);
    let rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].slots.len(), 1);
    assert_eq!(rows[0].local_to_world[12..15], [0., 0., 0.]);
    // The injected pair supplied the budget failure. The managed camera's typed take
    // still describes the edit that failed to reach the viewer.
    let snapshot = driver.host.graphics_snapshot().unwrap();
    assert_eq!(snapshot.record_renderers(0), Some([0].as_slice()));
    let [mesh] = snapshot.renderers.as_slice() else {
        panic!("expected one managed renderer")
    };
    assert_eq!(mesh.local_to_world[12..15], [-3., 0., 4.]);
    if idle {
        step_frame(&mut viewer, &mut driver, 2).unwrap();
        assert_eq!(
            inspect_pending(viewer.queued_offscreen_for_test().unwrap()),
            refused.baseline
        );
        let moved = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
        advance_valid_pair(&mut viewer, &mut driver, &refused, 3);
        assert!(Arc::ptr_eq(
            &moved,
            driver.accepted_base.as_ref().unwrap().objects_for_test()
        ));
    } else {
        advance_valid_pair(&mut viewer, &mut driver, &refused, 2);
    }
    let recovered = driver.accepted_base.as_ref().unwrap().objects_for_test();
    assert!(!Arc::ptr_eq(&rows, recovered));
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].object, rows[0].object);
    assert_eq!(recovered[0].mesh, rows[0].mesh);
    assert_eq!(recovered[0].slots, rows[0].slots);
    // Mesh presentation maps each native column (x, y, z, w) to (x, -z, y, w).
    let mut presented = mesh.local_to_world;
    for column in presented.chunks_exact_mut(4) {
        column.swap(1, 2);
        column[1] = -column[1];
    }
    assert_eq!(recovered[0].local_to_world[12..15], [-3., -4., 0.]);
    assert_eq!(recovered[0].local_to_world.as_slice(), presented.as_slice());
    assert_matches_fresh(&mut driver);
}

fn edit_scene(driver: &mut PlayerRetainedDriver) {
    use worldrunner_world_simulation::{PointerEvent, PointerWheel};
    let rows = driver.accepted_base.as_ref().unwrap().objects_for_test();
    if rows.is_empty() {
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
    } else {
        assert_eq!(rows[0].local_to_world[12..15], [0., 0., 0.]);
        let at = driver.host.input_time().unwrap() + std::time::Duration::from_nanos(1);
        driver
            .host
            .push_pointer(at, PointerEvent::Wheel(PointerWheel::Lines([-3., 0.75])))
            .unwrap();
    }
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
    edit_scene(driver);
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

pub(super) fn assert_matches_fresh(driver: &mut PlayerRetainedDriver) {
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

fn driver_and_viewer(fixture: &str) -> (RetainedHost, PlayerRetainedDriver) {
    let mut host = booted_fixture_host();
    let request = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../csharp/PortableFixture")
        .join(fixture);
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
    let (mut viewer, mut driver) = driver_and_viewer("lit-sprites.fixture");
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

#[test]
fn refused_managed_take_stays_drained_through_idle_and_fresh_input() {
    use worldrunner_world_simulation::{PointerEvent, PointerWheel};

    let _turn = fixture_turn();
    let (mut viewer, mut driver) = driver_and_viewer("next-take.fixture");
    advance_idle(&mut viewer, &mut driver);
    let accepted = driver.accepted_base.as_ref().unwrap();
    let plan = Arc::clone(accepted.plan());
    let rows = Arc::clone(accepted.objects_for_test());
    let seed = offer(&driver.gpu, &mut Pair::new(BASELINE));
    let baseline = inspect_pending(&seed);
    let earlier = viewer.offer_program_entries(seed);
    let (frames, work) = frame_counts(&driver);

    // Occupy the remaining storage for one update. Leave the real managed host
    // installed so only the driver can take the wheel's camera and blit.
    let pressure = occupy_remaining_storage(&mut driver);
    edit_scene(&mut driver);
    let error = step_frame(&mut viewer, &mut driver, 1).unwrap_err();
    assert!(
        matches!(&error, PlayError::Invalid(reason) if reason.starts_with("frame 1: frame refused by the GPU: rendertexture:Program/OverBudget:")),
        "{error}"
    );
    let kept = driver.accepted_base.as_ref().unwrap();
    assert!(Arc::ptr_eq(&plan, kept.plan()));
    assert!(Arc::ptr_eq(&rows, kept.objects_for_test()));
    assert_eq!(frame_counts(&driver), (frames + 1, work + 1));
    assert_refusal_trace(&driver);
    assert_eq!(
        inspect_pending(viewer.queued_offscreen_for_test().unwrap()),
        baseline
    );
    assert!(matches!(earlier.outcome(), OffscreenOutcome::Pending));

    assert!(
        driver
            .gpu
            .test_offscreen()
            .runtime_mut()
            .release_buffer(pressure)
            .unwrap()
    );
    step_frame(&mut viewer, &mut driver, 2).unwrap();
    assert_eq!(
        frame_counts(&driver),
        (frames + 2, work + 1),
        "idle replayed refused work"
    );
    assert_eq!(
        inspect_pending(viewer.queued_offscreen_for_test().unwrap()),
        baseline
    );
    assert!(matches!(earlier.outcome(), OffscreenOutcome::Pending));
    let moved = driver.accepted_base.as_ref().unwrap().objects_for_test();
    assert_eq!(moved[0].local_to_world[12..15], [-3., -4., 0.]);

    accept_fresh_input(&mut viewer, &mut driver, frames, work, || {
        assert!(matches!(earlier.outcome(), OffscreenOutcome::Replaced));
    });
}

fn occupy_remaining_storage(
    driver: &mut PlayerRetainedDriver,
) -> worldrunner_render_program::runtime::BufferHandle {
    let mut offscreen = driver.gpu.test_offscreen();
    let runtime = offscreen.runtime_mut();
    let free = usize::try_from(runtime.budget().0 - runtime.live_bytes()).unwrap();
    runtime
        .create_buffer("viewer refusal", &vec![0; free])
        .unwrap()
}

fn assert_refusal_trace(driver: &PlayerRetainedDriver) {
    let report = driver.gpu.report();
    let trace = report.work.last().unwrap();
    // Both input records reached the adapter. Neither survived storage admission.
    assert_eq!(
        (trace.records, trace.built, trace.camera_renders),
        (2, 0, 0)
    );
    assert_eq!(trace.phases.refusals, 1);
}

fn accept_fresh_input<F>(
    viewer: &mut RetainedHost,
    driver: &mut PlayerRetainedDriver,
    frames: u64,
    work: u64,
    verify_replacement: F,
) where
    F: FnOnce(),
{
    let at = driver.host.input_time().unwrap() + std::time::Duration::from_nanos(1);
    driver
        .host
        .push_pointer(at, PointerEvent::Wheel(PointerWheel::Lines([2., 0.25])))
        .unwrap();
    step_frame(viewer, driver, 3).unwrap();
    assert_eq!(frame_counts(driver), (frames + 3, work + 2));
    verify_replacement();
    assert_fresh_pair(viewer, driver);
    let drained = driver.host.graphics_snapshot().unwrap();
    assert!(drained.work.is_empty() && drained.record_sets.is_empty());
    assert_matches_fresh(driver);
}

fn assert_fresh_pair(viewer: &RetainedHost, driver: &PlayerRetainedDriver) {
    use worldrunner_render_post::contracts::TypedWork;

    let queued = viewer.queued_offscreen_for_test().unwrap();
    let [camera, blit] = queued.operations_for_test() else {
        panic!("expected only the fresh camera and blit");
    };
    assert_eq!(camera.id.stage.name, "offscreen camera");
    assert_eq!(blit.id.stage.name, "offscreen blit");
    let TypedWork::Fullscreen { pass, .. } = &blit.work else {
        panic!("expected the fixture's resampling blit");
    };
    let [Some(color)] = pass.colors.as_slice() else {
        panic!("expected a single destination");
    };
    // NextTakeFixture chooses a 32-wide texture for the refused negative wheel
    // and a 16-wide texture for the fresh positive wheel.
    assert_eq!(color.view.view().texture().width(), 16);
    assert_eq!(
        driver.gpu.test_offscreen().authority().submitted_serial(),
        0
    );

    let report = driver.gpu.report();
    let trace = report.work.last().unwrap();
    assert_eq!(
        (trace.records, trace.built, trace.camera_renders),
        (2, 2, 1),
        "{trace:?}"
    );
}
