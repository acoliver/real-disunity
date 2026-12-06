use super::*;

fn tracker() -> Tracker<u8> {
    Tracker::new([(1, 4), (2, 8), (3, 8)]).unwrap()
}

fn maps(t: &mut Tracker<u8>) {
    for (id, bytes) in [(3, &[9; 8][..]), (1, &[8; 4]), (2, &[9; 8])] {
        let owner = t.begin(&id).unwrap_or_else(Owner::new);
        t.end(&id, Some(&owner), Some(bytes));
    }
}

#[test]
fn role_order_keeps_every_raw_byte_including_padding() {
    let mut t = tracker();
    maps(&mut t);
    assert_eq!(t.finish().unwrap(), [vec![8; 4], vec![9; 8], vec![9; 8]]);
}

#[test]
fn guard_owner_distinguishes_two_arms() {
    let t = tracker();
    assert!(t.owner.same(&t.owner.share()));
    assert!(!t.owner.same(&tracker().owner));
}

#[test]
fn rejects_aliases_and_zero_length() {
    assert!(matches!(
        Tracker::new([(1, 4), (2, 8), (2, 8)]),
        Err(MapFault::Layout)
    ));
    assert!(matches!(
        Tracker::new([(1, 4), (2, 0), (3, 8)]),
        Err(MapFault::Layout)
    ));
}

#[test]
fn rejects_equal_bytes_from_stale_instance_or_no_begin() {
    for poison in [Some(tracker().owner), None] {
        let mut t = tracker();
        t.begin(&3);
        t.end(&3, poison.as_ref(), Some(&[9; 8]));
        maps(&mut t);
        assert_eq!(t.finish(), Err(MapFault::Owner));
    }
    let mut t = tracker();
    let live = t.owner.share();
    t.end(&3, Some(&live), Some(&[9; 8]));
    assert_eq!(t.finish(), Err(MapFault::Owner));
}

#[test]
fn rejects_extra_buffer_even_with_equal_bytes() {
    let mut t = tracker();
    assert!(t.begin(&4).is_none());
    t.end(&4, None, Some(&[9; 8]));
    maps(&mut t);
    assert_eq!(t.finish(), Err(MapFault::Unexpected));
}

#[test]
fn rejects_repeat_begin_and_repeat_read_stickily() {
    let mut t = tracker();
    assert!(t.begin(&1).is_some());
    assert!(t.begin(&1).is_none());
    maps(&mut t);
    assert_eq!(t.finish(), Err(MapFault::Repeated));
    let mut t = tracker();
    let owner = t.begin(&1).unwrap();
    t.end(&1, Some(&owner), Some(&[8; 4]));
    t.end(&1, Some(&owner), Some(&[8; 4]));
    assert_eq!(t.finish(), Err(MapFault::Repeated));
}

#[test]
fn rejects_short_extra_and_failed_maps_even_after_valid_bytes() {
    for (bytes, fault) in [
        (Some(&[9; 7][..]), MapFault::Length),
        (Some(&[9; 9][..]), MapFault::Length),
        (None, MapFault::Read),
    ] {
        let mut t = tracker();
        let owner = t.begin(&2).unwrap();
        t.end(&2, Some(&owner), bytes);
        maps(&mut t);
        assert_eq!(t.finish(), Err(fault));
    }
}

#[test]
fn refuses_incomplete_map_set() {
    let mut t = tracker();
    t.begin(&1);
    assert_eq!(t.finish(), Err(MapFault::Incomplete));
}

#[test]
fn api_fault_busy_is_distinct() {
    assert_ne!(MapFault::Busy, MapFault::Incomplete);
}
