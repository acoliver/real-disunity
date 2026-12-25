use super::*;

#[test]
fn a_listed_empty_mesh_does_not_take_over_opening_navigation() {
    use worldrunner_scene_viewer::{RetainedInput, WheelDelta};

    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    let opening = viewer.view().unwrap().unwrap();
    wheel(&mut driver, 5.);
    assert_eq!(publish_without_draws(&mut viewer, &mut driver, 0), opening);
    let zoom = RetainedInput::Wheel(WheelDelta::Lines([0., 1.]));
    driver.navigation.accept(&zoom, driver.size);
    let moved = publish_without_draws(&mut viewer, &mut driver, 1);
    assert_ne!(moved, opening);
    wheel(&mut driver, 6.);
    assert_eq!(
        publish_camera_frame(&mut viewer, &mut driver, 2, 1),
        fixture_view([0, 10_000, 0], [0, 0, 0], 90_000, [10, 1_000_000]),
    );
}

#[test]
fn a_listed_failed_mesh_keeps_the_refused_view_pending_until_repaired() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    let (visible, requested) = refuse_game_camera(&mut viewer, &mut driver);
    wheel(&mut driver, 7.);
    for frame in 3..=4 {
        let view = publish_without_draws(&mut viewer, &mut driver, frame);
        assert_eq!(game_camera(&driver), requested);
        assert_eq!(
            view, visible,
            "the listed mesh still has no drawable geometry"
        );
    }
    wheel(&mut driver, 2.);
    let recovered = publish_camera_frame(&mut viewer, &mut driver, 5, 1);
    assert_eq!(game_camera(&driver), requested);
    assert_eq!(
        recovered,
        fixture_view(
            [4_000, 12_000, 3_000],
            [4_000, 2_000, 3_000],
            55_000,
            [500, 120_000]
        ),
    );
}

fn publish_without_draws(
    viewer: &mut RetainedHost,
    driver: &mut PlayerRetainedDriver,
    frame: u64,
) -> SceneView {
    step_frame(viewer, driver, frame).unwrap();
    assert_eq!(
        driver
            .accepted_base
            .as_ref()
            .unwrap()
            .objects_for_test()
            .len(),
        1
    );
    viewer.publish_edits_for_test();
    assert!(
        viewer
            .published_scene_for_test()
            .geometry()
            .objects()
            .is_empty()
    );
    viewer.view().unwrap().unwrap()
}

#[test]
fn discarded_text_edit_recovers_while_the_game_camera_waits_for_geometry() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    let visible = publish_camera_frame(&mut viewer, &mut driver, 0, 1);
    let original_quads = viewer.published_ui_quads_for_test();
    assert!(original_quads > 1);
    wheel(&mut driver, 9.);
    assert_eq!(
        publish_camera_frame(&mut viewer, &mut driver, 1, 0),
        visible
    );
    let requested = game_camera(&driver);
    queue_settings(&mut viewer, 1_000_000);
    // The renderer returns and the label disappears in the same discarded update.
    wheel(&mut driver, 15.);
    step_frame(&mut viewer, &mut driver, 2).unwrap();
    assert_eq!(viewer.objects().count(), 1);
    assert_eq!(game_camera(&driver), requested);
    viewer.refuse_settings_for_test(&mut driver);
    assert_eq!(viewer.published_ui_quads_for_test(), original_quads);
    assert_eq!(viewer.view().unwrap().unwrap(), visible);
    assert_eq!(viewer.objects().count(), 0);

    wheel(&mut driver, 7.);
    let no_draw = publish_without_draws(&mut viewer, &mut driver, 3);
    let retry_quads = viewer.published_ui_quads_for_test();
    wheel(&mut driver, 13.);
    let no_lens = publish_camera_frame(&mut viewer, &mut driver, 4, 1);
    let repaired_quads = viewer.published_ui_quads_for_test();
    wheel(&mut driver, 14.);
    let recovered = publish_camera_frame(&mut viewer, &mut driver, 5, 1);
    assert_eq!([no_draw, no_lens], [visible, visible]);
    assert_eq!(game_camera(&driver), requested);
    assert_eq!(
        recovered,
        fixture_view(
            [4_000, 12_000, 3_000],
            [4_000, 2_000, 3_000],
            55_000,
            [500, 120_000]
        ),
    );
    assert_eq!(repaired_quads, original_quads);
    assert_eq!(viewer.published_ui_quads_for_test(), original_quads);
    assert_eq!(
        retry_quads + 1,
        original_quads,
        "the discarded label removal must reach the viewer before camera recovery"
    );
}

#[test]
fn retrying_a_discarded_overlay_resends_once_without_repacking_the_frame() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    let visible = publish_camera_frame(&mut viewer, &mut driver, 0, 1);
    let original = viewer.published_ui_quads_for_test();
    assert!(original > 1);
    queue_settings(&mut viewer, 1_000_000);
    wheel(&mut driver, 15.);
    step_frame(&mut viewer, &mut driver, 1).unwrap();
    let (updates, frames) = (driver.ui.updates, driver.ui.frames);
    viewer.refuse_settings_for_test(&mut driver);
    assert_eq!(viewer.published_ui_quads_for_test(), original);
    for frame in 2..=3 {
        assert_eq!(
            publish_camera_frame(&mut viewer, &mut driver, frame, 1),
            visible
        );
        assert_eq!(
            driver.ui.frames, frames,
            "retry must reuse the prepared frame"
        );
        assert_eq!(
            driver.ui.updates,
            updates + 1,
            "resend the discarded overlay exactly once"
        );
        assert_eq!(viewer.published_ui_quads_for_test() + 1, original);
    }
}

#[test]
fn text_only_change_shares_recovered_rows_while_the_game_view_is_pending() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    let (visible, requested) = refuse_game_camera(&mut viewer, &mut driver);
    wheel(&mut driver, 13.);
    assert_eq!(
        publish_camera_frame(&mut viewer, &mut driver, 3, 1),
        visible
    );
    let quads = viewer.published_ui_quads_for_test();
    assert!(quads > 1);
    let accepted = driver.accepted_base.as_ref().unwrap();
    let rows = Arc::clone(accepted.objects_for_test());
    let plan = Arc::clone(accepted.plan());
    let reconciliations = driver.tables.reconciliations;

    wheel(&mut driver, 1.);
    assert_eq!(
        publish_camera_frame(&mut viewer, &mut driver, 4, 1),
        visible
    );
    assert_eq!(viewer.published_ui_quads_for_test() + 1, quads);
    let edited = driver.accepted_base.as_ref().unwrap();
    assert!(!Arc::ptr_eq(&plan, edited.plan()));
    let shared = Arc::ptr_eq(&rows, edited.objects_for_test());
    let after_edit = driver.tables.reconciliations;

    wheel(&mut driver, 14.);
    let recovered = publish_camera_frame(&mut viewer, &mut driver, 5, 1);
    assert_eq!(game_camera(&driver), requested);
    assert_eq!(
        recovered,
        fixture_view(
            [4_000, 12_000, 3_000],
            [4_000, 2_000, 3_000],
            55_000,
            [500, 120_000]
        )
    );
    assert_eq!(viewer.published_ui_quads_for_test() + 1, quads);
    assert!(shared, "text-only edit copied the recovered mesh rows");
    assert_eq!(after_edit, reconciliations);
}
