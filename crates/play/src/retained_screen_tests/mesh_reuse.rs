//! Exercise retained rows through the real asset refresh and screen offer.
use super::{step_frame, window};
use crate::offscreen::tests::viewer_refusal::noop_player;
use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};
use crate::retained_driver::{
    PlayerRetainedDriver, RetainedHost, SceneLighting, SceneTables, viewer_options,
};
use std::{path::Path, sync::Arc, time::Duration};
use worldrunner_camera::{CameraState, ViewConvention, ViewHandedness};
use worldrunner_render_plan::{RenderScene, SceneCamera, SceneDirection, SceneSun};
use worldrunner_render_scene::{CameraPose, SceneView, Viewport};
use worldrunner_scene_viewer::RetainedUpdate;
use worldrunner_world_simulation::{PointerEvent, PointerWheel};

fn start() -> (RetainedHost, PlayerRetainedDriver) {
    let mut host = booted_fixture_host();
    let request = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../csharp/PortableFixture/retained-ui.fixture");
    host.run_slice(&request).unwrap();
    let mut window = window(&[]);
    window.max_frames = Some(6);
    let options = viewer_options(&window);
    let (lighting, _) = SceneLighting::start(&[], options.camera).unwrap();
    let scene = SceneTables::initial_scene(None).unwrap();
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

fn wheel(driver: &mut PlayerRetainedDriver, x: f64) {
    let at = driver.host.input_time().unwrap() + Duration::from_nanos(1);
    driver
        .host
        .push_pointer(at, PointerEvent::Wheel(PointerWheel::Lines([x, 0.])))
        .unwrap();
}

#[test]
fn retained_camera_adopts_lens_and_pose_only_with_mesh_objects() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    // The view basis maps game (x, y, z) to (x, -z, y).
    let populated = publish_camera_frame(&mut viewer, &mut driver, 0, 1);
    assert_eq!(
        populated,
        fixture_view([0, 10_000, 0], [0, 0, 0], 90_000, [10, 1_000_000]),
        "the first populated frame publishes the game's lens and pose"
    );
    let initial_camera = game_camera(&driver);

    wheel(&mut driver, 9.);
    let empty = publish_camera_frame(&mut viewer, &mut driver, 1, 0);
    let moved_camera = game_camera(&driver);
    assert_ne!(moved_camera.pose, initial_camera.pose, "game pose changed");
    assert_ne!(moved_camera.lens, initial_camera.lens, "game lens changed");
    assert_eq!(empty, populated, "empty rows preserve the visible camera");

    wheel(&mut driver, 10.);
    let repopulated = publish_camera_frame(&mut viewer, &mut driver, 2, 1);
    assert_eq!(game_camera(&driver), moved_camera, "only the mesh returned");
    assert_eq!(
        repopulated,
        fixture_view(
            [4_000, 12_000, 3_000],
            [4_000, 2_000, 3_000],
            55_000,
            [500, 120_000],
        ),
        "the returning mesh publishes the lens and pose first exported on the empty frame"
    );

    let stable = publish_camera_frame(&mut viewer, &mut driver, 3, 1);
    assert_eq!(stable, repopulated, "the unchanged frame keeps the view");
}

#[test]
fn repaired_geometry_and_a_usable_camera_must_arrive_together_after_refusal() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    let (visible, requested) = refuse_game_camera(&mut viewer, &mut driver);

    // Keep one renderer listed. Its mesh fails conversion while the camera is valid.
    wheel(&mut driver, 7.);
    step_frame(&mut viewer, &mut driver, 3).unwrap();
    viewer.publish_edits_for_test();
    assert_eq!(
        driver
            .accepted_base
            .as_ref()
            .unwrap()
            .objects_for_test()
            .len(),
        1
    );
    assert!(
        viewer
            .published_scene_for_test()
            .geometry()
            .objects()
            .is_empty()
    );
    assert_eq!(game_camera(&driver), requested);
    let no_draw = viewer.view().unwrap().unwrap();

    // Repair that mesh but temporarily switch to an unsupported projection.
    wheel(&mut driver, 13.);
    let no_lens = publish_camera_frame(&mut viewer, &mut driver, 4, 1);
    assert!(matches!(
        game_camera(&driver).lens,
        worldrunner_camera::CameraLens::Orthographic { .. }
    ));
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
    assert_eq!(
        [no_draw, no_lens],
        [visible, visible],
        "eligibility must hold on the same frame"
    );
}

fn refuse_game_camera(
    viewer: &mut RetainedHost,
    driver: &mut PlayerRetainedDriver,
) -> (SceneView, CameraState) {
    let initial = publish_camera_frame(viewer, driver, 0, 1);
    wheel(driver, 9.);
    assert_eq!(publish_camera_frame(viewer, driver, 1, 0), initial);
    let requested = game_camera(driver);

    queue_settings(viewer, 1_000_000);
    wheel(driver, 10.);
    step_frame(viewer, driver, 2).unwrap();
    assert_eq!(viewer.objects().count(), 1);
    assert_eq!(game_camera(driver), requested);
    viewer.refuse_settings_for_test(driver);
    assert!(driver.accepted_base.is_none());
    assert_eq!(viewer.objects().count(), 0);
    assert_eq!(viewer.view().unwrap().unwrap(), initial);

    (initial, requested)
}

#[test]
fn unchanged_populated_retry_recovers_the_refused_game_camera() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    let (_, requested) = refuse_game_camera(&mut viewer, &mut driver);

    // No input or camera edit tells the driver to send this view again.
    let recovered = publish_camera_frame(&mut viewer, &mut driver, 3, 1);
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
    assert_eq!(
        publish_camera_frame(&mut viewer, &mut driver, 4, 1),
        recovered
    );
}

#[test]
fn missing_camera_keeps_the_visible_view_until_the_same_camera_returns() {
    check_unavailable_retry(None);
}

#[test]
fn orthographic_camera_keeps_the_visible_view_until_perspective_returns() {
    check_unavailable_retry(Some(worldrunner_camera::CameraLens::Orthographic {
        half_height_meters: 5.0,
        near_meters: 0.5,
        far_meters: 120.0,
    }));
}

fn check_unavailable_retry(lens: Option<worldrunner_camera::CameraLens>) {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    let (visible, requested) = refuse_game_camera(&mut viewer, &mut driver);
    let unavailable = lens.map(|lens| CameraState { lens, ..requested });

    // Exercise both the first diagnostic and the quiet repeat with a drawable scene.
    for _ in 0..2 {
        driver
            .light_and_camera(&mut viewer, unavailable, 1)
            .unwrap();
        viewer.publish_edits_for_test();
        assert_eq!(
            viewer.view().unwrap().unwrap(),
            visible,
            "unavailable camera must retain the published view"
        );
    }
    let recovered = publish_camera_frame(&mut viewer, &mut driver, 3, 1);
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
    assert_eq!(
        publish_camera_frame(&mut viewer, &mut driver, 4, 1),
        recovered
    );
}

#[test]
fn camera_retry_after_settings_refusal_waits_for_a_populated_frame() {
    check_delayed_camera_retry(false);
}

#[test]
fn resizing_an_empty_retry_keeps_the_published_camera() {
    check_delayed_camera_retry(true);
}

fn check_delayed_camera_retry(resize: bool) {
    use worldrunner_scene_viewer::RetainedInput;

    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    let (initial, requested) = refuse_game_camera(&mut viewer, &mut driver);

    // The renderer disappears again before the refused view can be published.
    let original = viewer.size();
    if resize {
        viewer.input(RetainedInput::Resized([original[0] * 2, original[1]]));
    }
    let retained = viewer.view().unwrap().unwrap();
    assert_eq!(retained.eye_millimeters(), initial.eye_millimeters());
    assert_eq!(
        retained.clip_distances_meters().map(f32::to_bits),
        initial.clip_distances_meters().map(f32::to_bits)
    );
    wheel(&mut driver, 9.);
    assert_eq!(
        publish_camera_frame(&mut viewer, &mut driver, 3, 0),
        retained,
        "the empty retry must retain the published camera"
    );
    let [width, height] = viewer.size();
    assert_eq!(
        game_camera(&driver),
        CameraState {
            viewport: worldrunner_camera::Viewport { width, height },
            ..requested
        }
    );
    if resize {
        assert_eq!(driver.size, [original[0] * 2, original[1]]);
        viewer.input(RetainedInput::Resized(original));
    }
    wheel(&mut driver, 10.);
    let recovered = publish_camera_frame(&mut viewer, &mut driver, 4, 1);
    assert_eq!(game_camera(&driver), requested);
    assert_eq!(
        recovered,
        fixture_view(
            [4_000, 12_000, 3_000],
            [4_000, 2_000, 3_000],
            55_000,
            [500, 120_000],
        ),
        "the next populated frame must adopt the refused view"
    );
    assert_eq!(
        publish_camera_frame(&mut viewer, &mut driver, 5, 1),
        recovered
    );
}

#[test]
fn empty_frames_allow_opening_navigation_until_game_camera_adoption() {
    use worldrunner_scene_viewer::{RetainedInput, WheelDelta};

    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    let opening = viewer.view().unwrap().unwrap();
    let zoom = RetainedInput::Wheel(WheelDelta::Lines([0.0, 1.0]));
    driver.navigation.accept(&zoom, driver.size);
    wheel(&mut driver, 9.);
    let navigated = publish_camera_frame(&mut viewer, &mut driver, 0, 0);
    let game = fixture_view(
        [4_000, 12_000, 3_000],
        [4_000, 2_000, 3_000],
        55_000,
        [500, 120_000],
    );
    assert_ne!(navigated, opening, "zoom changes the opening view");
    assert_ne!(navigated, game, "the game has no objects yet");
    assert_eq!(
        publish_camera_frame(&mut viewer, &mut driver, 1, 0),
        navigated
    );
    wheel(&mut driver, 10.);
    assert_eq!(publish_camera_frame(&mut viewer, &mut driver, 2, 1), game);
    driver.navigation.accept(&zoom, driver.size);
    wheel(&mut driver, 9.);
    assert_eq!(publish_camera_frame(&mut viewer, &mut driver, 3, 0), game);
    wheel(&mut driver, 10.);
    assert_eq!(publish_camera_frame(&mut viewer, &mut driver, 4, 1), game);
}

fn publish_camera_frame(
    viewer: &mut RetainedHost,
    driver: &mut PlayerRetainedDriver,
    frame: u64,
    objects: usize,
) -> SceneView {
    step_frame(viewer, driver, frame).unwrap();
    let base = driver.accepted_base.as_ref().unwrap();
    assert_eq!(base.objects_for_test().len(), objects, "frame {frame} rows");
    viewer.publish_edits_for_test();
    let scene = viewer.published_scene_for_test();
    assert_eq!(
        scene.geometry().objects().len(),
        objects,
        "frame {frame} draws"
    );
    viewer.view().unwrap().unwrap()
}

fn game_camera(driver: &PlayerRetainedDriver) -> CameraState {
    let base = driver.accepted_base.as_ref().unwrap();
    base.plan()
        .camera_state
        .expect("the fixture exports a camera")
}

fn fixture_view(
    eye_millimeters: [i64; 3],
    target_millimeters: [i64; 3],
    vertical_fov_millidegrees: u32,
    [near_plane_millimeters, far_plane_millimeters]: [u32; 2],
) -> SceneView {
    SceneView::with_convention(
        CameraPose {
            eye_millimeters,
            target_millimeters,
        },
        SceneCamera {
            vertical_fov_millidegrees,
            near_plane_millimeters,
            far_plane_millimeters,
        },
        Viewport {
            width: super::SIZE,
            height: super::SIZE,
        },
        ViewConvention {
            handedness: ViewHandedness::DirectXLeftHanded,
        },
    )
    .unwrap()
}

#[test]
fn an_empty_mesh_stays_due_after_a_screen_refusal() {
    check_eviction(true);
}

#[test]
fn a_failed_conversion_stays_due_after_a_screen_refusal() {
    check_eviction(false);
}

fn check_eviction(empty: bool) {
    use crate::offscreen::tests::viewer_refusal::{BASELINE, BLOCK, Pair, second_offset};
    use worldrunner_render_program::unity::offscreen::OffscreenError;

    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    let rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    let (id, original) = viewer.objects().next().unwrap();
    let mesh = rows[0].mesh;
    let calls = driver.tables.reconciliations;

    // Halt after asset refresh but before scene reconciliation.
    let needed = second_offset(&driver.gpu) + BLOCK;
    driver.gpu.test_offscreen().set_constants_total_limit(BLOCK);
    let mut pair = Pair::new(BASELINE);
    pair.record();
    driver.test_frame_input = Some(pair);
    wheel(&mut driver, if empty { 5. } else { 7. });
    let error = step_frame(&mut viewer, &mut driver, 1).unwrap_err();
    let expected = OffscreenError::ConstantsOverBudget {
        needed,
        budget: BLOCK,
    };
    assert_eq!(
        error.to_string(),
        format!("frame 1: frame refused by the GPU: {expected}")
    );
    assert_eq!(viewer.object(id), Some(original));
    assert_eq!(driver.tables.reconciliations, calls);
    let broken = driver.host.player_mesh(mesh, 0).unwrap().unwrap();
    assert_eq!(broken.indices.is_empty(), empty);
    if !empty {
        assert!(matches!(
            crate::player_meshes::player_scene_mesh(&broken),
            Err(crate::player_meshes::MeshConversionError::OutOfRange(_))
        ));
    }
    assert!(driver.meshes.get(mesh).is_none());

    driver.test_frame_input = None;
    driver
        .gpu
        .test_offscreen()
        .set_constants_total_limit(needed);
    for frame in 2..=3 {
        step_frame(&mut viewer, &mut driver, frame).unwrap();
        assert!(Arc::ptr_eq(
            &rows,
            driver.accepted_base.as_ref().unwrap().objects_for_test()
        ));
        assert!(
            driver
                .host
                .player_mesh(mesh, broken.generation)
                .unwrap()
                .is_none()
        );
        assert!(viewer.object(id).is_none(), "stale draw after refusal");
        assert_eq!(viewer.objects().count(), 0);
    }
    assert_eq!(driver.tables.reconciliations, calls + 2);
    wheel(&mut driver, if empty { 6. } else { 2. });
    step_frame(&mut viewer, &mut driver, 4).unwrap();
    let (_, restored) = viewer.objects().next().unwrap();
    assert_eq!(restored.mesh(), original.mesh());
    let stored = driver
        .host
        .player_mesh(mesh, broken.generation)
        .unwrap()
        .unwrap();
    assert!(stored.generation > broken.generation);
    assert_eq!(
        driver.meshes.get(mesh).unwrap().mesh,
        crate::player_meshes::player_scene_mesh(&stored)
            .unwrap()
            .mesh
    );
}

#[test]
fn stable_rows_skip_tables_until_texels_change_or_the_base_is_lost() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    wheel(&mut driver, 3.);
    step_frame(&mut viewer, &mut driver, 1).unwrap();
    let rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    let image = rows[0].slots[0].texture;
    assert_ne!(image, 0);
    let generation = driver.player_textures.generation(image);
    let calls = driver.tables.reconciliations;
    step_frame(&mut viewer, &mut driver, 2).unwrap();
    assert_eq!(
        driver.tables.reconciliations, calls,
        "stable rows were walked"
    );
    wheel(&mut driver, 8.);
    step_frame(&mut viewer, &mut driver, 3).unwrap();
    assert!(Arc::ptr_eq(
        &rows,
        driver.accepted_base.as_ref().unwrap().objects_for_test()
    ));
    assert_ne!(driver.player_textures.generation(image), generation);
    assert_eq!(driver.tables.reconciliations, calls + 1);
    driver.accepted_base = None;
    step_frame(&mut viewer, &mut driver, 4).unwrap();
    assert_eq!(driver.tables.reconciliations, calls + 2);
    step_frame(&mut viewer, &mut driver, 5).unwrap();
    assert_eq!(driver.tables.reconciliations, calls + 2);
}

fn queue_settings(viewer: &mut RetainedHost, irradiance_micro: u64) {
    let sun = SceneSun {
        direction: SceneDirection::new([0, 0, 1_000_000]).unwrap(),
        irradiance_micro,
    };
    let effects = crate::scene_light::lit_effects(sun, viewer.options().camera).unwrap();
    viewer
        .apply(RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
}

fn live_mesh(scene: &RenderScene, indices: &[u32]) -> usize {
    let geometry = scene.geometry();
    assert_eq!(geometry.objects().len(), 1);
    let handle = geometry.objects()[0].mesh().raw() as usize;
    assert_eq!(geometry.meshes()[handle].lods()[0].indices(), indices);
    handle
}

#[test]
fn failed_conversion_removes_the_draw_even_after_settings_rollback() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    viewer.publish_edits_for_test();
    let rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    let (id, original) = viewer.objects().next().unwrap();
    let mesh = rows[0].mesh;
    queue_settings(&mut viewer, 1_000_000);
    wheel(&mut driver, 7.);
    step_frame(&mut viewer, &mut driver, 1).unwrap();
    let broken = driver.host.player_mesh(mesh, 0).unwrap().unwrap();
    assert!(!broken.indices.is_empty());
    assert!(matches!(
        crate::player_meshes::player_scene_mesh(&broken),
        Err(crate::player_meshes::MeshConversionError::OutOfRange(_))
    ));
    assert!(Arc::ptr_eq(
        &rows,
        driver.accepted_base.as_ref().unwrap().objects_for_test()
    ));
    assert!(driver.meshes.get(mesh).is_none());
    assert!(
        viewer.object(id).is_none(),
        "invalid conversion retained a draw"
    );
    viewer.refuse_settings_for_test(&mut driver);
    assert_eq!(viewer.object(id), Some(original));
    let calls = driver.tables.reconciliations;
    for (retry, frame) in (2..=3).enumerate() {
        step_frame(&mut viewer, &mut driver, frame).unwrap();
        viewer.publish_edits_for_test();
        assert!(
            driver
                .host
                .player_mesh(mesh, broken.generation)
                .unwrap()
                .is_none()
        );
        assert_eq!(driver.tables.reconciliations, calls + retry + 1);
        assert!(
            viewer.object(id).is_none(),
            "rollback restored the stale viewer object despite reconciliation"
        );
        assert!(
            viewer
                .published_scene_for_test()
                .geometry()
                .objects()
                .is_empty()
        );
    }
    assert_eq!(driver.tables.reconciliations, calls + 2);
    wheel(&mut driver, 2.);
    step_frame(&mut viewer, &mut driver, 4).unwrap();
    viewer.publish_edits_for_test();
    let recovered = viewer.published_scene_for_test();
    let handle = live_mesh(&recovered, &broken.indices);
    assert_eq!(handle, original.mesh().raw() as usize);
    assert_eq!(
        recovered.geometry().meshes()[handle].lods()[0].vertices()[0].position_millimeters[0],
        -18_000
    );
}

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
