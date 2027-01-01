use super::CpuProfile;
use std::time::Instant;
use worldrunner_render_post::contracts::encode_times::{self, EncodeTimes, Step};

fn timed_step(step: Step) {
    let guard = encode_times::measure(step);
    let start = Instant::now();
    while start.elapsed().is_zero() {
        std::hint::spin_loop();
    }
    drop(guard);
}

fn total(detail: &str, field: &str) -> u128 {
    detail
        .split_whitespace()
        .find_map(|part| part.strip_prefix(field))
        .unwrap()
        .parse::<u128>()
        .unwrap()
}

#[test]
fn encode_counter_detail_contains_step_totals_and_profile_resets_them() {
    encode_times::take();
    let profile = CpuProfile::begin().unwrap();
    timed_step(Step::Inputs);
    timed_step(Step::Record);
    CpuProfile::encode_counters();
    CpuProfile::encode_counters();
    let (rows, _) = profile.finish();
    let details: Vec<_> = rows
        .iter()
        .filter(|row| row.stage == "encode_counters")
        .map(|row| row.detail.as_deref().unwrap())
        .collect();
    assert_eq!(details.len(), 2);
    for field in [
        "encode_inputs_ns=",
        "encode_admit_ns=",
        "encode_prepare_ns=",
        "encode_record_ns=",
        "encode_finish_ns=",
        "encode_pass_begin_ns=",
        "encode_pass_draws_ns=",
        "encode_pass_end_ns=",
    ] {
        assert!(
            details[0].contains(field),
            "missing {field}: {}",
            details[0]
        );
        assert_eq!(total(details[1], field), 0, "second row retained {field}");
    }
    assert!(total(details[0], "encode_inputs_ns=") > 0);
    assert!(total(details[0], "encode_record_ns=") > 0);
    assert_eq!(encode_times::take(), EncodeTimes::default());
}

#[test]
fn enabling_a_new_profile_clears_previous_encode_totals() {
    encode_times::set_enabled(true);
    timed_step(Step::Inputs);
    assert!(encode_times::take().inputs > 0);
    timed_step(Step::Record);
    let profile = CpuProfile::begin().unwrap();
    assert_eq!(encode_times::take(), EncodeTimes::default());
    drop(profile);
}
