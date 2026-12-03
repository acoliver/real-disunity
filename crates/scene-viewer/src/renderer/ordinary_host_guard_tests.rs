use super::{paired_pre_take_matches, paired_recipe_waiting};

#[test]
fn paired_delivery_refuses_an_active_or_waiting_accumulated_recipe() {
    assert!(paired_recipe_waiting(true, false));
    assert!(paired_recipe_waiting(false, true));
    assert!(!paired_recipe_waiting(false, false));
}

#[test]
fn paired_delivery_does_not_treat_orphan_recipe_as_waiting_work() {
    let waiting_accumulated_recipe = false;
    assert!(!paired_recipe_waiting(false, waiting_accumulated_recipe));
}

#[test]
fn paired_pre_take_requires_exact_exclusive_request_and_clean_renderer() {
    let expected = (31, 8);
    assert!(paired_pre_take_matches(expected, Some(31), true, false));
    assert!(!paired_pre_take_matches(expected, Some(32), true, false));
    assert!(!paired_pre_take_matches(expected, None, true, false));
    assert!(!paired_pre_take_matches(expected, Some(31), false, false));
    assert!(!paired_pre_take_matches(expected, Some(31), true, true));
}
