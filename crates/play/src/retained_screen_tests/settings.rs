//! Asset generations and overlay edits can be discarded even when mesh rows never changed.
use super::{step_frame, window};
use crate::offscreen::tests::viewer_refusal::noop_player;
use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};
use crate::retained_driver::{
    PlayerRetainedDriver, RetainedHost, SceneLighting, SceneTables, viewer_options,
};
use std::{path::Path, sync::Arc, time::Duration};
use worldrunner_render_plan::{RenderScene, SceneDirection, SceneSun};
use worldrunner_scene_viewer::RetainedUpdate;
use worldrunner_world_simulation::{PointerEvent, PointerWheel, ui::UiTexture};

fn start() -> (RetainedHost, PlayerRetainedDriver) {
    let mut host = booted_fixture_host();
    let request = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../csharp/PortableFixture/retained-ui.fixture");
    host.run_slice(&request).unwrap();
    let window = window(&[]);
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

fn wheel(driver: &mut PlayerRetainedDriver, x: f64) {
    let at = driver.host.input_time().unwrap() + Duration::from_nanos(1);
    driver
        .host
        .push_pointer(at, PointerEvent::Wheel(PointerWheel::Lines([x, 0.])))
        .unwrap();
}

#[test]
fn enabled_renderer_drops_empty_mesh_until_restored() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    viewer.publish_edits_for_test();
    let rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    assert_eq!(rows.len(), 1);
    let mesh = rows[0].mesh;
    let original = driver.host.player_mesh(mesh, 0).unwrap().unwrap();
    assert_eq!(original.indices, [0, 2, 1, 0, 3, 2]);
    let handle = live_mesh(&viewer.published_scene_for_test(), &original.indices);

    wheel(&mut driver, 5.);
    let mut generation = original.generation;
    for frame in 1..=2 {
        step_frame(&mut viewer, &mut driver, frame).unwrap();
        viewer.publish_edits_for_test();
        assert!(Arc::ptr_eq(
            &rows,
            driver.accepted_base.as_ref().unwrap().objects_for_test()
        ));
        let empty = driver.host.player_mesh(mesh, 0).unwrap().unwrap();
        if frame == 1 {
            assert!(empty.generation > generation);
            generation = empty.generation;
        }
        assert_eq!(empty.generation, generation);
        assert!(empty.indices.is_empty() && empty.submeshes.is_empty());
        assert!(driver.meshes.get(mesh).is_none());
        let scene = viewer.published_scene_for_test();
        assert_eq!(scene.geometry().objects().len(), 0, "empty frame {frame}");
    }

    wheel(&mut driver, 6.);
    step_frame(&mut viewer, &mut driver, 3).unwrap();
    viewer.publish_edits_for_test();
    assert!(Arc::ptr_eq(
        &rows,
        driver.accepted_base.as_ref().unwrap().objects_for_test()
    ));
    let restored = driver.host.player_mesh(mesh, 0).unwrap().unwrap();
    assert!(restored.generation > generation);
    assert_eq!(restored.indices, [0, 3, 2]);
    let after = viewer.published_scene_for_test();
    assert_eq!(live_mesh(&after, &restored.indices), handle);
    assert_eq!(
        after.geometry().meshes()[handle],
        driver.meshes.get(mesh).unwrap().mesh
    );
}

fn live_mesh(scene: &RenderScene, indices: &[u32]) -> usize {
    let geometry = scene.geometry();
    assert_eq!(geometry.objects().len(), 1);
    let handle = geometry.objects()[0].mesh().raw() as usize;
    assert_eq!(geometry.meshes()[handle].lods()[0].indices(), indices);
    handle
}

#[test]
fn refusing_earlier_settings_replays_the_empty_mesh_removal() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    viewer.publish_edits_for_test();
    let rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    assert_eq!(rows.len(), 1);
    let renderer = rows[0].object;
    let mesh = rows[0].mesh;
    let (old_id, object) = viewer.objects().next().unwrap();
    let published = viewer.published_scene_for_test();
    assert_eq!(published.geometry().objects(), &[object]);
    assert_eq!(driver.tables.placed_id(renderer), Some(old_id));

    // A refusal discards the removal only if the settings precede it in the queue.
    queue_settings(&mut viewer, 1_000_000);
    wheel(&mut driver, 5.);
    step_frame(&mut viewer, &mut driver, 1).unwrap();
    assert!(Arc::ptr_eq(
        &rows,
        driver.accepted_base.as_ref().unwrap().objects_for_test()
    ));
    let empty = driver.host.player_mesh(mesh, 0).unwrap().unwrap();
    assert!(empty.indices.is_empty() && empty.submeshes.is_empty());
    let accepted = viewer.accepted_scene_for_test();
    assert!(accepted.geometry().objects().is_empty());
    assert_eq!(viewer.object(old_id), None);

    viewer.refuse_settings_for_test(&mut driver);
    assert_eq!(viewer.object(old_id), Some(object));
    assert_eq!(driver.tables.placed_id(renderer), None);
    let published = viewer.published_scene_for_test();
    assert_eq!(published.geometry().objects(), &[object]);

    step_frame(&mut viewer, &mut driver, 2).unwrap();
    viewer.publish_edits_for_test();
    assert_eq!(
        driver.accepted_base.as_ref().unwrap().objects_for_test(),
        &rows
    );
    let unchanged = driver.host.player_mesh(mesh, 0).unwrap().unwrap();
    assert_eq!(unchanged.generation, empty.generation);
    assert!(unchanged.indices.is_empty() && unchanged.submeshes.is_empty());
    assert!(
        viewer.object(old_id).is_none(),
        "the restored ID survived the empty frame"
    );
    let after = viewer.published_scene_for_test();
    assert!(after.geometry().objects().is_empty());
}

#[test]
fn refused_settings_resend_replaced_mesh_on_text_only_change() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    viewer.publish_edits_for_test();
    let before = viewer.published_scene_for_test();
    let quads = viewer.published_ui_quads_for_test();
    assert!(quads > 1);
    let rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    let mesh = rows[0].mesh;
    let x = |viewer: &RetainedHost| {
        viewer.published_scene_for_test().geometry().meshes()[0].lods()[0].vertices()[0]
            .position_millimeters[0]
    };
    assert_eq!(x(&viewer), -20_000);
    queue_settings(&mut viewer, 1_000_000);
    wheel(&mut driver, 2.);
    step_frame(&mut viewer, &mut driver, 1).unwrap();
    assert!(Arc::ptr_eq(
        &rows,
        driver.accepted_base.as_ref().unwrap().objects_for_test()
    ));
    assert_eq!(
        driver.meshes.get(mesh).unwrap().mesh.lods()[0].vertices()[0].position_millimeters[0],
        -18_000
    );
    viewer.refuse_settings_for_test(&mut driver);
    assert!(driver.accepted_base.is_none());
    assert_eq!(viewer.published_scene_for_test(), before);
    assert_eq!(viewer.published_ui_quads_for_test(), quads);
    wheel(&mut driver, 1.);
    step_frame(&mut viewer, &mut driver, 2).unwrap();
    viewer.publish_edits_for_test();
    assert_eq!(viewer.published_ui_quads_for_test() + 1, quads);
    assert_eq!(
        x(&viewer),
        -18_000,
        "discarded replacement must reach the viewer"
    );
    assert_eq!(
        viewer.published_scene_for_test().geometry().meshes()[0],
        driver.meshes.get(mesh).unwrap().mesh
    );
}

#[test]
fn refused_settings_resend_discarded_overlay_even_when_unchanged() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    viewer.publish_edits_for_test();
    let quads = viewer.published_ui_quads_for_test();
    let scene = viewer.published_scene_for_test();
    queue_settings(&mut viewer, 1_000_000);
    wheel(&mut driver, 1.);
    step_frame(&mut viewer, &mut driver, 1).unwrap();
    assert!(viewer.preparations_in_flight() >= 2);
    viewer.refuse_settings_for_test(&mut driver);
    assert_eq!(viewer.published_ui_quads_for_test(), quads);
    step_frame(&mut viewer, &mut driver, 2).unwrap();
    viewer.publish_edits_for_test();
    assert_eq!(viewer.published_ui_quads_for_test() + 1, quads);
    assert_eq!(viewer.published_scene_for_test(), scene);
}

#[test]
fn refused_settings_recover_material_slot_on_text_only_change() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    viewer.publish_edits_for_test();
    let before = viewer.published_scene_for_test();
    let rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    assert_eq!(rows[0].slots[0].texture, 0);
    assert_eq!(before.geometry().objects()[0].material().raw(), 0);
    let quads = viewer.published_ui_quads_for_test();
    queue_settings(&mut viewer, 1_000_000);
    wheel(&mut driver, 3.);
    step_frame(&mut viewer, &mut driver, 1).unwrap();
    let discarded = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    let image = discarded[0].slots[0].texture;
    assert_ne!(image, 0);
    assert_eq!(discarded[0].mesh, rows[0].mesh);
    let no_text = driver.host.ui_presentation().unwrap();
    viewer.refuse_settings_for_test(&mut driver);
    assert!(driver.accepted_base.is_none());
    assert_eq!(viewer.published_scene_for_test(), before);
    assert_eq!(viewer.published_ui_quads_for_test(), quads);

    wheel(&mut driver, 4.);
    step_frame(&mut viewer, &mut driver, 2).unwrap();
    viewer.publish_edits_for_test();
    let current = driver.accepted_base.as_ref().unwrap().objects_for_test();
    assert!(!Arc::ptr_eq(current, &discarded));
    assert_eq!(current, &discarded);
    assert_ne!(driver.host.ui_presentation().unwrap(), no_text);
    assert_eq!(viewer.published_ui_quads_for_test(), quads);
    let scene = viewer.published_scene_for_test();
    assert_eq!(scene.geometry().objects().len(), 1);
    let object = scene.geometry().objects()[0];
    assert_ne!(object.material().raw(), 0, "material append was lost");
    let material = &scene.resources().materials()[object.material().raw() as usize];
    assert_ne!(material.albedo().raw(), 0);
    assert_eq!(
        scene.resources().textures()[material.albedo().raw() as usize],
        *driver.sprites.textures[&image]
    );
    assert_eq!(
        scene.geometry().meshes()[object.mesh().raw() as usize],
        driver.meshes.get(current[0].mesh).unwrap().mesh
    );
    super::offscreen_refusal::assert_matches_fresh(&mut driver);
}

#[test]
fn refused_settings_resend_replaced_texels_once_under_the_published_handle() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    wheel(&mut driver, 3.);
    step_frame(&mut viewer, &mut driver, 1).unwrap();
    viewer.publish_edits_for_test();
    let before = viewer.published_scene_for_test();
    let object = before.geometry().objects()[0];
    let handle = before.resources().materials()[object.material().raw() as usize].albedo();
    assert_ne!(handle.raw(), 0);
    let index = handle.raw() as usize;
    let rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    let image = rows[0].slots[0].texture;
    let blue = &before.resources().textures()[index];
    assert_eq!(blue, &*driver.sprites.textures[&image]);

    queue_settings(&mut viewer, 1_000_000);
    wheel(&mut driver, 2.);
    step_frame(&mut viewer, &mut driver, 2).unwrap();
    assert_ne!(blue, &*driver.sprites.textures[&image]);
    viewer.refuse_settings_for_test(&mut driver);
    assert_eq!(viewer.published_scene_for_test(), before);
    wheel(&mut driver, 1.);
    step_frame(&mut viewer, &mut driver, 3).unwrap();
    viewer.publish_edits_for_test();
    let recovered = viewer.published_scene_for_test();
    assert_eq!(recovered.geometry().objects(), &[object]);
    assert_eq!(
        recovered.resources().materials(),
        before.resources().materials()
    );
    assert_eq!(
        recovered.resources().textures().len(),
        before.resources().textures().len()
    );
    assert_eq!(
        recovered.resources().textures()[index],
        *driver.sprites.textures[&image]
    );
    assert_eq!(
        driver.accepted_base.as_ref().unwrap().objects_for_test(),
        &rows
    );
    let recovered_rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    let sent = driver.ui.updates;
    step_frame(&mut viewer, &mut driver, 4).unwrap();
    assert_eq!(driver.ui.updates, sent);
    assert!(Arc::ptr_eq(
        &recovered_rows,
        driver.accepted_base.as_ref().unwrap().objects_for_test()
    ));
    assert_eq!(viewer.preparations_in_flight(), 0);
    super::offscreen_refusal::assert_matches_fresh(&mut driver);
}

fn queue_two_settings(
    viewer: &mut RetainedHost,
    driver: &mut PlayerRetainedDriver,
    base: &RenderScene,
) -> (usize, RenderScene, RenderScene) {
    queue_settings(viewer, 1_000_000);
    wheel(driver, 3.);
    step_frame(viewer, driver, 1).unwrap();
    let prefix = viewer.preparations_in_flight();
    let a = viewer.accepted_scene_for_test();
    let cleared = driver.host.ui_presentation().unwrap();
    assert!(prefix >= 2);
    assert_ne!(a.effects(), base.effects());
    assert_ne!(a.geometry().objects(), base.geometry().objects());
    assert_ne!(a.resources().materials(), base.resources().materials());
    assert_eq!(a.geometry().meshes(), base.geometry().meshes());

    queue_settings(viewer, 2_000_000);
    wheel(driver, 2.);
    step_frame(viewer, driver, 2).unwrap();
    let b = viewer.accepted_scene_for_test();
    assert!(viewer.preparations_in_flight() >= prefix + 2);
    assert_ne!(b.effects(), a.effects());
    assert_eq!(b.geometry().objects(), a.geometry().objects());
    assert_ne!(b.geometry().meshes(), a.geometry().meshes());
    assert_eq!(b.resources().materials(), a.resources().materials());
    assert_ne!(b.resources().textures(), a.resources().textures());
    assert_ne!(driver.host.ui_presentation().unwrap(), cleared);
    (prefix, a, b)
}

fn assert_visible_assets(scene: &RenderScene, driver: &PlayerRetainedDriver) {
    let rows = driver.accepted_base.as_ref().unwrap().objects_for_test();
    assert_eq!(scene.geometry().objects().len(), 1);
    let object = scene.geometry().objects()[0];
    assert_ne!(object.material().raw(), 0);
    let material = &scene.resources().materials()[object.material().raw() as usize];
    assert_ne!(material.albedo().raw(), 0);
    assert_eq!(
        scene.resources().textures()[material.albedo().raw() as usize],
        *driver.sprites.textures[&rows[0].slots[0].texture]
    );
    assert_eq!(
        scene.geometry().meshes()[object.mesh().raw() as usize],
        driver.meshes.get(rows[0].mesh).unwrap().mesh
    );
}

fn check_refusal_and_recovery(
    viewer: &mut RetainedHost,
    driver: &mut PlayerRetainedDriver,
    surviving: &RenderScene,
    b: &RenderScene,
    quads_without_text: usize,
) {
    let rows = Arc::clone(driver.accepted_base.as_ref().unwrap().objects_for_test());
    let image = UiTexture::Image(rows[0].slots[0].texture);
    let overlay = Arc::clone(viewer.published_overlay_for_test().unwrap());
    let old_image = overlay
        .textures_for_test()
        .find(|(key, _)| *key == image)
        .unwrap()
        .1;
    let generation = viewer.accepted_generation();
    viewer.refuse_settings_for_test(driver);
    assert!(driver.accepted_base.is_none());
    assert_eq!(viewer.preparations_in_flight(), 0);
    assert_eq!(&viewer.published_scene_for_test(), surviving);
    assert!(Arc::ptr_eq(
        viewer.published_overlay_for_test().unwrap(),
        &overlay
    ));

    wheel(driver, 1.);
    step_frame(viewer, driver, 3).unwrap();
    assert!(viewer.accepted_generation() > generation);
    viewer.publish_edits_for_test();
    let recovered = viewer.published_scene_for_test();
    assert_eq!(recovered.geometry(), b.geometry());
    assert_eq!(recovered.resources(), b.resources());
    assert_eq!(recovered.effects(), surviving.effects());
    let hud = viewer.published_overlay_for_test().unwrap();
    assert!(!Arc::ptr_eq(hud, &overlay));
    assert_eq!(hud.quad_count(), quads_without_text);
    assert!(
        !hud.textures_for_test()
            .any(|(key, _)| matches!(key, UiTexture::Coverage(_)))
    );
    let new_image = hud
        .textures_for_test()
        .find(|(key, _)| *key == image)
        .unwrap()
        .1;
    assert_ne!(new_image, old_image);
    assert_eq!(
        new_image,
        &*driver.sprites.textures[&rows[0].slots[0].texture]
    );
    assert_eq!(
        driver.accepted_base.as_ref().unwrap().objects_for_test(),
        &rows
    );
    assert_visible_assets(&recovered, driver);
    super::offscreen_refusal::assert_matches_fresh(driver);
}

#[test]
fn refusing_b_preserves_published_a() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    viewer.publish_edits_for_test();
    let base = viewer.published_scene_for_test();
    let quads = viewer.published_ui_quads_for_test();
    let (prefix, a, b) = queue_two_settings(&mut viewer, &mut driver, &base);
    for _ in 0..prefix {
        viewer.publish_next_edit_for_test();
    }
    assert_eq!(viewer.published_ui_quads_for_test() + 1, quads);
    check_refusal_and_recovery(&mut viewer, &mut driver, &a, &b, quads - 1);
}

#[test]
fn refusing_a_discards_b_and_preserves_published_base() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = start();
    step_frame(&mut viewer, &mut driver, 0).unwrap();
    viewer.publish_edits_for_test();
    let base = viewer.published_scene_for_test();
    let overlay = Arc::clone(viewer.published_overlay_for_test().unwrap());
    assert!(
        overlay
            .textures_for_test()
            .any(|(key, _)| matches!(key, UiTexture::Coverage(_)))
    );
    let (_, _, b) = queue_two_settings(&mut viewer, &mut driver, &base);
    assert!(Arc::ptr_eq(
        viewer.published_overlay_for_test().unwrap(),
        &overlay
    ));
    check_refusal_and_recovery(
        &mut viewer,
        &mut driver,
        &base,
        &b,
        overlay.quad_count() - 1,
    );
}
