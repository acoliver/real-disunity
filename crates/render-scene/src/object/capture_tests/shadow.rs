//! Shadow receivers: the object sources that sample the directional shadow map at set two, in
//! the contexts that carry one, with the shadow group of two frame slots.

use super::{Case, Target, capture_scenes};
use crate::dynamic::capture_tests::context;
use crate::dynamic::capture_tests::shadow_fixture::groups;
use crate::dynamic::capture_tests::shadow_receivers::{SETS, pipelines};
use crate::pipeline::PipelineKey;

#[test]
fn shadow_receiving_objects_draw_in_every_shadow_slot() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = context();
    let shadow = groups(&context);
    let (mut run, mut skipped) = (0, 0);
    for set in &SETS {
        if !set.supported(&context) {
            println!(
                "OBJECT-CAPTURE config={} skipped: format or samples unsupported",
                set.name
            );
            skipped += 1;
            continue;
        }
        let (built, screen) = pipelines(&context, set);
        let formats = set.formats();
        for (slot, group) in shadow.iter().enumerate() {
            let name = format!("{}-slot{slot}", set.name);
            let (keys, compared) = capture_scenes(
                &context,
                &Case {
                    name: &name,
                    scene: "",
                    target: Target {
                        formats: &formats,
                        samples: set.samples,
                    },
                    pipelines: &built,
                    screen: screen.as_ref(),
                    shadow: Some(group),
                    mask: 0,
                },
                None,
            );
            assert_eq!(
                keys.len(),
                PipelineKey::ALL.len(),
                "{name}: every key is drawn"
            );
            run += compared;
        }
    }
    println!("OBJECT-CAPTURE-SUMMARY set=shadow captures={run} skipped={skipped}");
    assert_eq!(skipped, 0, "a skipped capture fails");
}
