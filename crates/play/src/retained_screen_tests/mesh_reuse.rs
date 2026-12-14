//! Exercise retained rows through the real asset refresh and screen offer.
use super::{step_frame, window};
use crate::offscreen::tests::viewer_refusal::noop_player;
use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};
use crate::retained_driver::{
    PlayerRetainedDriver, RetainedHost, SceneLighting, SceneTables, viewer_options,
};
use std::{path::Path, sync::Arc, time::Duration};
use worldrunner_render_plan::{RenderScene, SceneDirection, SceneSun};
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
