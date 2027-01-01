use super::CpuProfile;
use worldrunner_render_post::contracts::encode_times::{self, EncodeTimes, Step};

#[test]
fn encode_counter_detail_contains_step_totals_and_profile_resets_them() {
    encode_times::take();
    let profile = CpuProfile::begin().unwrap();
    encode_times::set_enabled(true);
    drop(encode_times::measure(Step::Inputs));
    drop(encode_times::measure(Step::Record));
    CpuProfile::encode_counters();
    let (rows, _) = profile.finish();
    let detail = rows
        .iter()
        .find(|row| row.stage == "encode_counters")
        .and_then(|row| row.detail.as_deref())
        .unwrap();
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
        assert!(detail.contains(field), "missing {field}: {detail}");
    }
    let total = |field: &str| {
        detail
            .split_whitespace()
            .find_map(|part| part.strip_prefix(field))
            .unwrap()
            .parse::<u128>()
            .unwrap()
    };
    assert!(total("encode_inputs_ns=") > 0);
    assert!(total("encode_record_ns=") > 0);
    assert_eq!(encode_times::take(), EncodeTimes::default());
}

#[test]
fn enabling_a_new_profile_clears_previous_encode_totals() {
    encode_times::set_enabled(true);
    drop(encode_times::measure(Step::Inputs));
    assert!(encode_times::take().inputs > 0);
    drop(CpuProfile::begin().unwrap());
    assert_eq!(encode_times::take(), EncodeTimes::default());
}
