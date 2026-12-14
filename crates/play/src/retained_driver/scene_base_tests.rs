use super::{Changes, SceneBase, can_skip_tables};
use crate::driver::FIRST_COVERAGE_TEXTURE;
use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};
use std::{path::Path, sync::Arc};
use worldrunner_disunity_runtime::DisunityHost;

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
