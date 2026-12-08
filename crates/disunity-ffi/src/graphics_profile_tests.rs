use crate::profile::*;

#[test]
fn buffered_records_are_drained_once_for_the_requested_world() {
    clear_profile_records();
    record_profile(7, "phase", "snapshot_take", 12);
    record_profile(8, "phase", "snapshot_encode", 24);

    let records = drain_profile_records(7);

    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0],
        "[native-phase] world=7 stage=snapshot_take ns=12"
    );
    assert!(drain_profile_records(7).is_empty());
    assert_eq!(drain_profile_records(8).len(), 1);
}

#[test]
fn presentation_records_remain_buffered_until_the_report_drain() {
    clear_profile_records();
    record_profile(7, "presentation", "ui_snapshot", 9);

    assert_eq!(pending_profile_records(7), 1);
    assert_eq!(drain_profile_records(7).len(), 1);
    assert_eq!(pending_profile_records(7), 0);
}

#[test]
fn mutation_samples_are_grouped_by_world_and_api_family() {
    record_mutation_sample(7, "graphics", 3, 11);
    record_mutation_sample(8, "graphics", 5, 13);

    let samples = take_mutation_samples(7);

    assert_eq!(samples["graphics"].calls, 1);
    assert_eq!(samples["graphics"].lock_ns, 3);
    assert_eq!(samples["graphics"].work_ns, 11);
    assert_eq!(take_mutation_samples(7).len(), 0);

    let other_world = take_mutation_samples(8);
    assert_eq!(other_world["graphics"].calls, 1);
    assert_eq!(other_world["graphics"].lock_ns, 5);
    assert_eq!(other_world["graphics"].work_ns, 13);
}

#[test]
fn mutation_family_names_describe_api_families() {
    assert_eq!(mutation_family("/src/graphics.rs"), "graphics");
    assert_eq!(mutation_family("/src/camera.rs"), "presentation");
}
