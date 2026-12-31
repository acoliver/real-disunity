use super::{FrameError, GameFramePlan, PassEntry};
use worldrunner_render_post::{GamePlace, PassSlot};

fn entry(occurrence: u32) -> PassEntry {
    PassEntry::nth(PassSlot::Game(GamePlace::BeforeOpaque), occurrence)
}

fn declared() -> [PassEntry; 4] {
    [entry(14), entry(7), entry(17), entry(518)]
}

fn assert_mismatch(
    expected: &[PassEntry],
    actual: &[PassEntry],
    ordinal: usize,
    expected_name: &str,
    actual_name: &str,
) {
    assert_eq!(
        GameFramePlan::validate_draw_entries(expected, actual),
        Err(FrameError::FeaturePreparation {
            feature: "game pass source",
            reason: format!(
                "draw entry ordinal {ordinal}: expected {expected_name}, actual {actual_name}"
            ),
        })
    );
}

#[test]
fn same_place_occurrences_match_in_declaration_order_without_sorting() {
    let entries = declared();
    assert_eq!(
        GameFramePlan::validate_draw_entries(&entries, &entries),
        Ok(())
    );
}

#[test]
fn no_declared_or_actual_draw_entries_is_valid() {
    assert_eq!(GameFramePlan::validate_draw_entries(&[], &[]), Ok(()));
}

#[test]
fn stale_occurrence_reports_the_first_divergent_ordinal() {
    let expected = declared();
    let actual = [entry(14), entry(15), entry(17), entry(518)];
    assert_mismatch(
        &expected,
        &actual,
        1,
        "Game(BeforeOpaque)#7",
        "Game(BeforeOpaque)#15",
    );
}

#[test]
fn same_occurrence_at_a_different_place_is_a_mismatch() {
    let expected = declared();
    let actual = [
        entry(14),
        PassEntry::nth(PassSlot::Game(GamePlace::AfterOpaque), 7),
        entry(17),
        entry(518),
    ];
    assert_mismatch(
        &expected,
        &actual,
        1,
        "Game(BeforeOpaque)#7",
        "Game(AfterOpaque)#7",
    );
}

#[test]
fn permutation_is_rejected_at_its_first_different_entry() {
    let expected = declared();
    let actual = [entry(14), entry(17), entry(7), entry(518)];
    assert_mismatch(
        &expected,
        &actual,
        1,
        "Game(BeforeOpaque)#7",
        "Game(BeforeOpaque)#17",
    );
}

#[test]
fn missing_final_entry_reports_missing_actual_entry() {
    let expected = declared();
    let actual = [entry(14), entry(7), entry(17)];
    assert_mismatch(&expected, &actual, 3, "Game(BeforeOpaque)#518", "missing");
}

#[test]
fn extra_final_entry_reports_missing_expected_entry() {
    let expected = declared();
    let actual = [entry(14), entry(7), entry(17), entry(518), entry(519)];
    assert_mismatch(&expected, &actual, 4, "missing", "Game(BeforeOpaque)#519");
}

#[test]
fn first_divergence_wins_when_both_slices_differ_more_than_once() {
    let expected = declared();
    let actual = [entry(2), entry(3), entry(4), entry(5)];
    assert_mismatch(
        &expected,
        &actual,
        0,
        "Game(BeforeOpaque)#14",
        "Game(BeforeOpaque)#2",
    );
}
