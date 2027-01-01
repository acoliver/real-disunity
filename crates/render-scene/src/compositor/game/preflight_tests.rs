use super::{FrameError, GameFramePlan, PassEntry};
use worldrunner_render_post::{GameFeatureId, GamePassId, PassSlot};

fn id(pass: &'static str, index: u32) -> GamePassId {
    GamePassId {
        feature: GameFeatureId::new("preflight"),
        pass,
        index,
    }
}

fn entry(index: u32) -> PassEntry {
    PassEntry::new(PassSlot::Game(id("draw", index)))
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
fn same_feature_indices_match_in_declaration_order_without_sorting() {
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
fn stale_index_reports_the_first_divergent_ordinal() {
    let expected = declared();
    let actual = [entry(14), entry(15), entry(17), entry(518)];
    assert_mismatch(
        &expected,
        &actual,
        1,
        "Game(preflight/draw#7)",
        "Game(preflight/draw#15)",
    );
}

#[test]
fn same_index_under_a_different_pass_name_is_a_mismatch() {
    let expected = declared();
    let actual = [
        entry(14),
        PassEntry::new(PassSlot::Game(id("other-draw", 7))),
        entry(17),
        entry(518),
    ];
    assert_mismatch(
        &expected,
        &actual,
        1,
        "Game(preflight/draw#7)",
        "Game(preflight/other-draw#7)",
    );
}

#[test]
fn first_divergence_wins_when_both_slices_differ_more_than_once() {
    let expected = declared();
    let actual = [entry(2), entry(3), entry(4), entry(5)];
    assert_mismatch(
        &expected,
        &actual,
        0,
        "Game(preflight/draw#14)",
        "Game(preflight/draw#2)",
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
        "Game(preflight/draw#7)",
        "Game(preflight/draw#17)",
    );
}

#[test]
fn missing_final_entry_reports_missing_actual_entry() {
    let expected = declared();
    let actual = [entry(14), entry(7), entry(17)];
    assert_mismatch(&expected, &actual, 3, "Game(preflight/draw#518)", "missing");
}

#[test]
fn extra_final_entry_reports_missing_expected_entry() {
    let expected = declared();
    let actual = [entry(14), entry(7), entry(17), entry(518), entry(519)];
    assert_mismatch(&expected, &actual, 4, "missing", "Game(preflight/draw#519)");
}

#[test]
fn preparation_uses_the_authored_index_order() {
    let entries = declared();
    let actual = [entry(14), entry(7), entry(17), entry(518)];
    assert_eq!(
        GameFramePlan::validate_draw_entries(&entries, &actual),
        Ok(())
    );
}
