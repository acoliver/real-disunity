use std::cell::Cell;

use super::{BuildKind, Counters, ListBuild, ListMode, ReplayMetrics, ReplayMiss};
use crate::unity::offscreen::list_stamp::{GlobalsMismatch, StampMismatch};

fn measure(cause: GlobalsMismatch) -> ReplayMetrics {
    let counters = Counters::default();
    let measured = Cell::default();
    let mut build = ListBuild::new(ListMode::Replay, BuildKind::Ordinary, true);
    build.built = 1;
    build.miss(ReplayMiss::Stamp(StampMismatch::Globals(cause)));
    build.count(&counters, Some(&measured));
    measured.get()
}

#[test]
fn globals_reads_miss_is_counted() {
    assert_eq!(
        measure(GlobalsMismatch::Reads),
        ReplayMetrics {
            eligible: 1,
            stamp_globals: 1,
            stamp_globals_reads: 1,
            ..Default::default()
        }
    );
}

#[test]
fn globals_rest_miss_is_counted() {
    assert_eq!(
        measure(GlobalsMismatch::Rest),
        ReplayMetrics {
            eligible: 1,
            stamp_globals: 1,
            stamp_globals_rest: 1,
            ..Default::default()
        }
    );
}

#[test]
fn globals_no_plan_miss_is_counted() {
    assert_eq!(
        measure(GlobalsMismatch::NoPlan),
        ReplayMetrics {
            eligible: 1,
            stamp_globals: 1,
            stamp_globals_no_plan: 1,
            ..Default::default()
        }
    );
}

#[test]
fn globals_repack_miss_is_counted() {
    assert_eq!(
        measure(GlobalsMismatch::Repack),
        ReplayMetrics {
            eligible: 1,
            stamp_globals: 1,
            stamp_globals_repack: 1,
            ..Default::default()
        }
    );
}

#[test]
fn globals_effects_miss_is_counted() {
    assert_eq!(
        measure(GlobalsMismatch::Effects),
        ReplayMetrics {
            eligible: 1,
            stamp_globals: 1,
            stamp_globals_effects: 1,
            ..Default::default()
        }
    );
}
