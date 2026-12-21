use super::entries_match;
use worldrunner_render_post::{GamePlace, PassEntry, PassSlot};

#[test]
fn prepared_entries_match_declared_order() {
    let first = PassEntry::new(PassSlot::Game(GamePlace::BeforeOpaque));
    let second = PassEntry::nth(PassSlot::Game(GamePlace::BeforeOpaque), 1);
    assert!(entries_match(&[first, second], &[first, second]));
    assert!(!entries_match(&[first, second], &[second, first]));
    assert!(!entries_match(&[first, second], &[first]));
    assert!(!entries_match(&[first], &[first, first]));
}
