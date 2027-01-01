use super::{Changes, PlayerRetainedDriver, SceneBase, UiPresentation, can_skip_tables};
use crate::driver::FIRST_COVERAGE_TEXTURE;
use crate::offscreen::tests::viewer_refusal::noop_player;
use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};
use crate::retained_driver::{SceneLighting, retained_screen_tests, viewer_options};
use std::{path::Path, sync::Arc};
use worldrunner_disunity_runtime::DisunityHost;
use worldrunner_world_simulation::{PointerEvent, PointerWheel};

fn fetch(host: &mut DisunityHost, accepted: Option<&SceneBase>, expected: &str) -> SceneBase {
    let export = host
        .export_presentation_from_base([64, 64], FIRST_COVERAGE_TEXTURE, accepted.map(|s| &s.base))
        .unwrap();
    let mut reads = 0;
    let (candidate, disposition) = SceneBase::from_export(export, accepted, || {
        reads += 1;
        host.mesh_objects()
    })
    .unwrap();
    assert_eq!(disposition, expected);
    assert_eq!(reads, usize::from(expected != "same"));
    assert_eq!(candidate.objects.len(), 1);
    assert_eq!(candidate.objects[0].slots.len(), 1);
    candidate
}

#[test]
fn same_shares_accepted_slots_and_a_rejected_edit_recovers_with_fresh_rows() {
    let _turn = fixture_turn();
    let mut host = booted_fixture_host();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../csharp/PortableFixture/retained-ui.fixture");
    host.run_slice(&path).unwrap();
    host.export_presentation([64, 64], FIRST_COVERAGE_TEXTURE)
        .unwrap();
    let renderer = host.mesh_objects().unwrap()[0].object;
    host.set_position(renderer, [2., 0., 0.]).unwrap();
    let first = fetch(&mut host, None, "full");
    let accepted = fetch(&mut host, Some(&first), "same");
    let reused = Arc::ptr_eq(&first.objects, &accepted.objects);
    assert!(reused);
    let mut changes = Changes::default();
    let rows = &accepted.objects;
    assert!(can_skip_tables(reused, &changes, 1, rows.len()));
    assert!(!can_skip_tables(reused, &changes, 0, rows.len()));
    changes.meshes.insert(rows[0].mesh);
    assert!(!can_skip_tables(reused, &changes, 1, rows.len()));
    changes.meshes.clear();
    changes.textures.insert(12);
    assert!(!can_skip_tables(reused, &changes, 1, rows.len()));

    host.set_position(renderer, [-3., 0., 0.]).unwrap();
    let rejected = fetch(&mut host, Some(&accepted), "changed");
    let x = |scene: &SceneBase| scene.objects[0].local_to_world[12].to_bits();
    assert_eq!(x(&accepted), 2_f32.to_bits());
    assert_eq!(x(&rejected), (-3_f32).to_bits());
    // Simulate refusal by resubmitting the previous accepted base.
    let recovered = fetch(&mut host, Some(&accepted), "full");
    assert_eq!(recovered.objects, rejected.objects);
    assert!(!Arc::ptr_eq(&recovered.objects, &rejected.objects));
    let same = fetch(&mut host, Some(&recovered), "same");
    assert!(Arc::ptr_eq(&same.objects, &recovered.objects));
    assert_eq!(
        same.objects[0].slots.as_ptr(),
        recovered.objects[0].slots.as_ptr()
    );
    host.unload_slice().unwrap();
}

fn ui_host() -> DisunityHost {
    let mut host = booted_fixture_host();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../csharp/PortableFixture/retained-ui.fixture");
    host.run_slice(&path).unwrap();
    host.set_screen(64, 64).unwrap();
    host.advance(16_000_000, 1_000_000_000).unwrap();
    host
}

fn edit(host: &mut DisunityHost, wheel: f64) {
    let at = host.input_time().unwrap() + std::time::Duration::from_nanos(1);
    host.push_pointer(at, PointerEvent::Wheel(PointerWheel::Lines([wheel, 0.])))
        .unwrap();
    host.advance(16_000_000, 1_000_000_000).unwrap();
}

#[test]
fn only_text_changes_skip_mesh_copy_out() {
    let _turn = fixture_turn();
    let mut host = ui_host();
    let accepted = fetch(&mut host, None, "full");
    let before = host.ui_presentation().unwrap();
    edit(&mut host, 1.);
    let export = host
        .export_presentation_from_base([64, 64], FIRST_COVERAGE_TEXTURE, Some(&accepted.base))
        .unwrap();
    let (changed, disposition) = SceneBase::from_export(export, Some(&accepted), || {
        panic!("text edit copied mesh rows")
    })
    .unwrap();
    assert_eq!(disposition, "changed");
    assert!(Arc::ptr_eq(&accepted.objects, &changed.objects));
    assert!(!Arc::ptr_eq(accepted.plan(), changed.plan()));
    assert_ne!(before, host.ui_presentation().unwrap());
    // A declined UI update also invalidates the previous observation token.
    let recovered = fetch(&mut host, Some(&accepted), "full");
    assert_eq!(recovered.objects, changed.objects);
    assert!(!Arc::ptr_eq(&recovered.objects, &accepted.objects));
    host.unload_slice().unwrap();
}

fn fetch_ui(driver: &mut PlayerRetainedDriver, expected: &str) -> (SceneBase, UiPresentation) {
    let (export, _) = driver.export_candidate().unwrap();
    let (candidate, ui, disposition) = driver.fetch_scene(export).unwrap();
    driver.refresh_stock_scene(&candidate.objects).unwrap();
    assert_eq!(disposition, expected);
    assert_eq!(ui, driver.host.ui_presentation().unwrap());
    (candidate, ui)
}

fn ui_driver() -> PlayerRetainedDriver {
    let window = retained_screen_tests::window(&[]);
    let (lighting, _) = SceneLighting::start(&[], viewer_options(&window).camera).unwrap();
    PlayerRetainedDriver::new(
        ui_host(),
        &window,
        lighting,
        noop_player(),
        &crate::GpuLaunch::default(),
    )
    .unwrap()
}

#[test]
fn changed_rows_track_slot_edits_and_shared_rows_still_refresh_assets() {
    let _turn = fixture_turn();
    let mut driver = ui_driver();
    let (initial, ui) = fetch_ui(&mut driver, "full");
    let rows = Arc::clone(&initial.objects);
    let mesh = rows[0].mesh;
    let vertex_x = |driver: &PlayerRetainedDriver| {
        driver.meshes.get(mesh).unwrap().mesh.lods()[0].vertices()[0].position_millimeters[0]
    };
    assert_eq!(vertex_x(&driver), -20_000);
    assert!(driver.meshes.take_changed().contains(&mesh));
    let images = driver.player_textures.take_changed();
    let generations: std::collections::BTreeMap<_, _> = images
        .into_iter()
        .map(|id| (id, driver.player_textures.generation(id)))
        .collect();
    driver.accepted_base = Some(initial);
    edit(&mut driver.host, 1.);
    let (text, without_text) = fetch_ui(&mut driver, "changed");
    assert_ne!(without_text, ui);
    assert_eq!(without_text.draws.len() + 1, ui.draws.len());
    assert!(driver.meshes.take_changed().is_empty());
    assert!(driver.player_textures.take_changed().is_empty());
    driver.accepted_base = Some(text);
    edit(&mut driver.host, 2.);
    let (assets, one_letter) = fetch_ui(&mut driver, "changed");
    assert_eq!(one_letter, ui);
    assert!(driver.meshes.take_changed().contains(&mesh));
    assert_eq!(vertex_x(&driver), -18_000);
    let changed = driver.player_textures.take_changed();
    let image = crate::player_ui::graphic_textures(&ui)
        .find(|id| changed.contains(id))
        .unwrap();
    assert!(driver.player_textures.generation(image) > generations[&image]);
    let asset_rows = Arc::clone(&assets.objects);
    let text_rows = Arc::clone(&driver.accepted_base.as_ref().unwrap().objects);
    driver.accepted_base = Some(assets);
    edit(&mut driver.host, 3.);
    let (rejected, edited_ui) = fetch_ui(&mut driver, "changed");
    assert_eq!(edited_ui, without_text);
    assert!(!Arc::ptr_eq(&asset_rows, &rejected.objects));
    assert_eq!(rows[0].slots[0].texture, 0);
    assert_eq!(rejected.objects[0].slots[0].texture, image);
    let (full, _) = fetch_ui(&mut driver, "full");
    assert!(!Arc::ptr_eq(&rejected.objects, &full.objects));
    assert_eq!(full.objects, rejected.objects);
    assert!(!Arc::ptr_eq(&asset_rows, &full.objects));
    assert!(Arc::ptr_eq(&rows, &text_rows));
    assert!(Arc::ptr_eq(&rows, &asset_rows));
    driver.host.unload_slice().unwrap();
}

fn screen_offer_driver() -> (super::RetainedHost, PlayerRetainedDriver) {
    let mut host = booted_fixture_host();
    let request = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../csharp/PortableFixture/screen-mesh.fixture");
    host.run_slice(&request).unwrap();
    let mut window = retained_screen_tests::window(&[]);
    window.max_frames = Some(12);
    let options = viewer_options(&window);
    let (lighting, _) = SceneLighting::start(&[], options.camera).unwrap();
    let viewer = super::RetainedHost::new(
        crate::scene_tables::SceneTables::initial_scene(None).unwrap(),
        options,
    )
    .unwrap();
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

fn advance(driver: &mut PlayerRetainedDriver, viewer: &mut super::RetainedHost, frame: u64) {
    driver
        .step(
            viewer,
            &worldrunner_scene_viewer::RetainedTick {
                frame,
                elapsed: std::time::Duration::ZERO,
                dt: std::time::Duration::from_millis(16),
            },
        )
        .unwrap_or_else(|error| panic!("frame {frame}: {error}"));
}

fn advance_until_offered(driver: &mut PlayerRetainedDriver, viewer: &mut super::RetainedHost) {
    let mut frame = 0;
    while driver.gpu.game_screen().is_none() {
        assert!(frame < 8, "the screen was never offered");
        advance(driver, viewer, frame);
        frame += 1;
    }
    advance(driver, viewer, frame);
    assert!(driver.screen_offered, "the viewer shows the game screen");
}

fn counter_detail(rows: &[worldrunner_scene_viewer::cpu_profile::CpuSpan]) -> String {
    rows.iter()
        .find(|row| row.stage == "work_counters")
        .and_then(|row| row.detail.clone())
        .unwrap_or_default()
}
struct OfferCheck {
    name: &'static str,
    resize: [u32; 2],
    withdrawn: bool,
    /// Where the game camera's own object moves between the offer and the checked update.
    moved: Option<[f32; 3]>,
}

fn check_offer(
    case: &OfferCheck,
    driver: &mut PlayerRetainedDriver,
    viewer: &mut super::RetainedHost,
    rows: &[worldrunner_scene_viewer::cpu_profile::CpuSpan],
    old: [i64; 3],
) {
    let stages: Vec<_> = rows.iter().map(|row| row.stage).collect();
    let counters = counter_detail(rows);
    if case.withdrawn {
        assert_withdrawn_offer(case, driver, viewer, &stages, &counters);
        return;
    }
    assert_active_offer(case, driver, &stages, &counters, old);
}

fn move_offer_camera(driver: &mut PlayerRetainedDriver, to: [f32; 3]) {
    // ScreenMeshFixture places its camera, and nothing else, at z = -10.
    let objects = driver.host.export_objects().unwrap();
    let cameras: Vec<_> = objects
        .iter()
        .filter(|o| o.z.to_bits() == (-10_f32).to_bits())
        .collect();
    assert_eq!(cameras.len(), 1, "one camera object: {objects:?}");
    driver.host.set_position(cameras[0].object, to).unwrap();
}

fn assert_reoffer_after_withdrawal(
    driver: &mut PlayerRetainedDriver,
    viewer: &mut super::RetainedHost,
) {
    driver.gpu.set_screen(Some([64, 64]));
    viewer.input(worldrunner_scene_viewer::RetainedInput::Resized([64, 64]));
    advance(driver, viewer, 7);
    assert!(driver.screen_offered, "screen re-offered after withdrawal");
    let profile = crate::update_timing::Profile::frame_profile(8).unwrap();
    advance(driver, viewer, 8);
    let (rows, _) = profile.finish();
    assert!(
        counter_detail(&rows).contains("presentation=screen"),
        "re-offer update uses the screen path: {}",
        counter_detail(&rows)
    );
    assert!(
        !rows.iter().any(|row| row.stage == "presentation_export"),
        "re-offer update skips export"
    );
}

fn assert_withdrawn_offer(
    case: &OfferCheck,
    driver: &PlayerRetainedDriver,
    viewer: &super::RetainedHost,
    stages: &[&str],
    counters: &str,
) {
    let name = case.name;
    assert!(
        !driver.screen_offered,
        "{name}: screen offer must be withdrawn before checking export"
    );
    assert!(
        stages.contains(&"presentation_export"),
        "{name}: withdrawal must export: {stages:?}"
    );
    assert!(
        stages.contains(&"scene_fetch"),
        "{name}: withdrawal must fetch"
    );
    assert!(
        counters.contains("presentation=full"),
        "{name}: full export: {counters}"
    );
    let base = driver.accepted_base.as_ref().expect("frame accepted");
    assert_eq!(
        base.objects_for_test().len(),
        1,
        "{name}: objects on the withdrawal update"
    );
    assert_eq!(
        viewer.objects().count(),
        1,
        "{name}: stock scene draws again"
    );
}

fn assert_active_offer(
    case: &OfferCheck,
    driver: &PlayerRetainedDriver,
    stages: &[&str],
    counters: &str,
    old: [i64; 3],
) {
    let name = case.name;
    for stage in ["presentation_export", "presentation_prepare", "scene_fetch"] {
        assert!(
            !stages.contains(&stage),
            "{name}: {stage} ran on a screen frame: {stages:?}"
        );
    }
    assert!(
        counters.contains("presentation=screen"),
        "{name}: counters: {counters}"
    );
    assert!(
        driver.gpu.game_screen().is_some(),
        "{name}: screen still offered"
    );
    assert!(
        driver.start.following(),
        "{name}: window follows the game camera"
    );
    let eye = queued_eye(driver);
    let Some(to) = case.moved else {
        assert_eq!(eye, old, "{name}: queued eye");
        return;
    };
    // The camera moved along x only, so the published eye moves by exactly that much
    // along x (either sign, as the view convention decides) and nowhere else.
    let along_x = crate::player_meshes::round_to_i64(f64::from(to[0]) * 1000.).unwrap();
    assert_ne!(eye, old, "{name}: queued eye follows the moved camera");
    assert_eq!(
        [(eye[0] - old[0]).abs(), eye[1] - old[1], eye[2] - old[2]],
        [along_x, 0, 0],
        "{name}: queued eye {eye:?} from {old:?}"
    );
}

/// The eye Play last queued for the viewer. These tests run the viewer without a renderer, so
/// its published view stays the opening one; the queued camera is what the window will show.
fn queued_eye(driver: &PlayerRetainedDriver) -> [i64; 3] {
    driver.publication.queued_for_test().0.eye_millimeters
}

/// While the game screen is offered an update skips the export and fetch,
/// withdrawing it re-exports in full on that same update, and the window
/// keeps following the game camera.
#[test]
fn the_offered_screen_skips_export_until_withdrawal() {
    for case in [
        OfferCheck {
            name: "offered",
            resize: [64, 64],
            withdrawn: false,
            moved: None,
        },
        OfferCheck {
            name: "withdrawn",
            resize: [128, 64],
            withdrawn: true,
            moved: None,
        },
        OfferCheck {
            name: "camera",
            resize: [64, 64],
            withdrawn: false,
            moved: Some([3., 0., -10.]),
        },
    ] {
        let _turn = fixture_turn();
        let (mut viewer, mut driver) = screen_offer_driver();
        advance_until_offered(&mut driver, &mut viewer);
        assert_eq!(viewer.objects().count(), 0, "stock scene released");
        let old = queued_eye(&driver);
        assert_ne!(
            old,
            [0, -10_000, 5_000],
            "the window follows the game camera, not the opening view"
        );
        assert!(
            driver.gpu.game_screen().is_some(),
            "screen offered before the resize"
        );
        viewer.input(worldrunner_scene_viewer::RetainedInput::Resized(
            case.resize,
        ));
        assert_eq!(viewer.size(), case.resize, "resize applies at once");
        if case.withdrawn {
            driver.gpu.set_screen(None);
        }
        if let Some(to) = case.moved {
            move_offer_camera(&mut driver, to);
        }
        let profile = crate::update_timing::Profile::frame_profile(6).unwrap();
        advance(&mut driver, &mut viewer, 6);
        let (rows, _) = profile.finish();
        assert_eq!(driver.size, case.resize, "the update took the resize");
        check_offer(&case, &mut driver, &mut viewer, &rows, old);
        if case.withdrawn {
            assert_reoffer_after_withdrawal(&mut driver, &mut viewer);
        }
    }
}

/// A screen frame prepares the UI without an export, so its counters must carry the profile of
/// that refresh, and only when the update is profiled.
#[test]
fn a_profiled_screen_frame_reports_its_own_prepare() {
    let _turn = fixture_turn();
    let (mut viewer, mut driver) = screen_offer_driver();
    advance_until_offered(&mut driver, &mut viewer);
    for (frame, profiled) in [(9, false), (10, true)] {
        driver.update_phase_timers = profiled;
        let profile = crate::update_timing::Profile::frame_profile(frame).unwrap();
        advance(&mut driver, &mut viewer, frame);
        let (rows, _) = profile.finish();
        let counters = counter_detail(&rows);
        assert!(
            counters.contains("presentation=screen"),
            "frame {frame} shows the screen: {counters}"
        );
        for field in ["prepare_decision=screen", "ui_canvases=", "ui_changed="] {
            assert_eq!(
                counters.contains(field),
                profiled,
                "frame {frame}, profiled {profiled}, {field}: {counters}"
            );
        }
    }
}
