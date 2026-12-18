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
