use super::*;

fn armed() -> Tracker<u8, 2> {
    Tracker::new([(2, 8), (3, 8)]).unwrap()
}

#[test]
fn exact_terminal_map_owner_matches() {
    let mut tracked = armed();
    let map = tracked.begin(&3).unwrap();
    assert_eq!(tracked.confirm_terminal_mapping(&3, Some(&map)), Ok(()));
}

#[test]
fn stale_owner_for_same_buffer_is_sticky() {
    let mut tracked = armed();
    let map = tracked.begin(&3).unwrap();
    let stale = armed().begin(&3).unwrap();
    assert_eq!(
        tracked.confirm_terminal_mapping(&3, Some(&stale)),
        Err(MapFault::Owner)
    );
    assert_eq!(
        tracked.confirm_terminal_mapping(&3, Some(&map)),
        Err(MapFault::Owner)
    );
    assert_eq!(tracked.finish(), Err(MapFault::Owner));
}

#[test]
fn unobserved_mapping_for_same_buffer_cannot_borrow_another_maps_begin() {
    let mut tracked = armed();
    let _ = tracked.begin(&3).unwrap();
    assert_eq!(
        tracked.confirm_terminal_mapping(&3, None),
        Err(MapFault::Owner)
    );
    assert_eq!(tracked.finish(), Err(MapFault::Owner));
}
