use super::{PageArrays, PageArraysError, PageState};

#[test]
fn candidate_reuses_published_slots_and_preserves_requested_production_order() {
    let mut pages = PageArrays::new(3, ["colour"]);
    let first = pages.request_candidate([10, 20]).unwrap();
    assert_eq!(first.production(), &[(10, 0), (20, 1)]);
    let retry = pages.retry_candidate().unwrap();
    assert_eq!(retry.production(), first.production());
}

#[test]
fn insufficient_slots_does_not_change_the_published_mapping() {
    let mut pages = PageArrays::new(2, ["colour"]);
    let mut empty = PageArrays::new(2, ["colour"]);
    assert_eq!(
        empty.request_candidate([10, 20, 30]),
        Err(PageArraysError::InsufficientSlots)
    );
    assert_eq!(empty.state(10), None);
    assert_eq!(empty.state(20), None);
    assert_eq!(empty.state(30), None);
    let first = pages.request_candidate([10, 20]).unwrap();
    assert_eq!(first.selection(), &[(10, 0), (20, 1)]);
    assert_eq!(pages.state(10), Some(PageState::Missing));
    assert_eq!(pages.state(20), Some(PageState::Missing));
    assert_eq!(pages.state(30), None);
}

#[test]
fn a_new_page_stays_missing_until_its_publication_is_resolved() {
    let mut pages = PageArrays::new(1, ["colour"]);
    let plan = pages.request_candidate([7]).unwrap();
    assert_eq!(plan.production(), &[(7, 0)]);
    assert_eq!(pages.state(7), Some(PageState::Missing));
}

#[test]
fn source_slots_are_exclusive_for_live_pages() {
    let mut pages = PageArrays::with_source_layers(2, ["colour"], 1);
    assert_eq!(pages.submit_source(1).unwrap(), 0);
    assert_eq!(
        pages.submit_source(2),
        Err(PageArraysError::SourceLayersFull)
    );
    pages.finish_source(1).unwrap();
    assert_eq!(pages.submit_source(2).unwrap(), 0);
}
