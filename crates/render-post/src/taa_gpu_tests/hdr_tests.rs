use super::*;

#[test]
fn native_history_caps_only_positive_scene_overflow_before_filtering() {
    use crate::taa_hdr_test_input::{capped, scene};
    let history = noisy([13, 7], 3);
    let mut case = Case::new(capped([13, 7]), history);
    case.jitter = [0.3125, -0.4375];
    let expected = assert_matches_reference(&case, "main native formula on capped scene");
    case.color = scene([13, 7]);
    let (actual, history) = run(&case);
    assert_eq!(actual, expected);
    assert_eq!(history, expected);
}
