//! Both typed callers take the live global table in a CPU-only fixture.

use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

use worldrunner_disunity_runtime::DisunityHost;
use worldrunner_world_simulation::graphics::{GraphicsSnapshot, OffscreenWork, PropertyValue};
use worldrunner_world_simulation::{PointerEvent, PointerWheel};

use crate::retained_driver::ui_tests::{booted_fixture_host, fixture_turn};

const EDITED: &str = "_RetainedEdited";
const UNTOUCHED: &str = "_RetainedUntouched";
const WHEELS: [f64; 5] = [1., 1., -1., 1., 1.];

fn load_fixture(host: &mut DisunityHost) {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../csharp/PortableFixture/retained-globals.fixture");
    host.run_slice(&fixture).unwrap();
}

fn advance_fixture(host: &mut DisunityHost, wheel: f64) {
    let at = host.input_time().unwrap() + Duration::from_nanos(1);
    host.push_pointer(at, PointerEvent::Wheel(PointerWheel::Lines([wheel, 0.])))
        .unwrap();
    host.advance(16_000_000, 1_000_000_000).unwrap();
}

#[test]
fn host_take_shares_retained_global_table() {
    let _turn = fixture_turn();
    let mut host = booted_fixture_host();
    load_fixture(&mut host);
    let snapshots = WHEELS.map(|wheel| {
        advance_fixture(&mut host, wheel);
        host.graphics_snapshot().unwrap()
    });
    assert!(host.graphics_snapshot().unwrap().work.is_empty());
    host.unload_slice().unwrap();
    assert_retained_globals(&snapshots);
}

#[test]
fn flush_take_shares_retained_global_table() {
    let _turn = fixture_turn();
    let mut host = booted_fixture_host();
    let pending = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&pending);
    host.set_gpu_flush(Box::new(move |flush| {
        let snapshot = flush.snapshot().map_err(|error| error.to_string())?;
        log.borrow_mut().push(snapshot);
        Ok(())
    }))
    .unwrap();
    load_fixture(&mut host);
    let snapshots = WHEELS.map(|wheel| {
        advance_fixture(&mut host, wheel);
        let mut pending = pending.borrow_mut();
        assert_eq!(pending.len(), 1, "one real flush per fixture update");
        pending.pop().unwrap()
    });
    assert!(host.graphics_snapshot().unwrap().work.is_empty());
    host.unload_slice().unwrap();
    assert_retained_globals(&snapshots);
}

fn assert_retained_globals(snapshots: &[GraphicsSnapshot; WHEELS.len()]) {
    let [first, same, ordered, edited, same_edited] = snapshots;
    for (snapshot, value) in snapshots.iter().zip([0.25, 0.25, 0.25, 0.75, 0.75]) {
        let global = snapshot
            .global
            .as_ref()
            .expect("a nonempty take has globals");
        assert_eq!(global.properties.floats.len(), 2);
        assert_eq!(global.properties.float(EDITED), Some(value));
        assert_eq!(global.properties.float(UNTOUCHED), Some(4.));
    }
    assert!(matches!(
        first.work.as_slice(),
        [OffscreenWork::Blit { .. }]
    ));
    assert_eq!(same.work.as_slice(), first.work.as_slice());
    assert_eq!(edited.work.as_slice(), first.work.as_slice());
    assert_eq!(same_edited.work.as_slice(), first.work.as_slice());
    assert_eq!(
        ordered.work.as_slice(),
        [
            first.work[0].clone(),
            OffscreenWork::SetGlobal(PropertyValue::Float(EDITED.into(), 0.75))
        ],
        "the edit follows the blit; replay still starts at the held old value"
    );
    assert!(
        !first.global.ptr_eq(&edited.global),
        "an edit needs new storage"
    );
    assert_eq!(
        [
            first.global.ptr_eq(&same.global),
            edited.global.ptr_eq(&same_edited.global)
        ],
        [true, true],
        "unchanged global tables must share storage before and after the edit"
    );
}
