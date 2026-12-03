use super::*;

fn baseline() -> Active<u8> {
    Active::Baseline(Tracker::new([(2, 4), (3, 8)]).unwrap())
}

fn measured() -> Active<u8> {
    Active::Measured(Tracker::new([(1, 4), (2, 4), (3, 8)]).unwrap())
}

fn read(active: &mut Active<u8>, id: u8, bytes: &[u8]) {
    let owner = active.begin(&id).unwrap_or_else(Owner::new);
    active.end(&id, Some(&owner), Some(bytes));
}

fn baseline_bytes(active: Active<u8>) -> Result<[Vec<u8>; 2], MapFault> {
    let Active::Baseline(tracker) = active else {
        panic!("expected baseline tracker");
    };
    tracker.finish()
}

#[test]
fn baseline_keeps_exactly_pre_and_terminal_in_role_order() {
    let mut active = baseline();
    read(&mut active, 3, &[9; 8]);
    read(&mut active, 2, &[8; 4]);
    assert_eq!(baseline_bytes(active), Ok([vec![8; 4], vec![9; 8]]));
}

#[test]
fn baseline_rejects_alias_and_zero_length() {
    for expected in [[(2, 4), (2, 4)], [(2, 4), (3, 0)]] {
        assert!(matches!(Tracker::new(expected), Err(MapFault::Layout)));
    }
}

#[test]
fn baseline_rejects_unexpected_atlas_in_either_callback() {
    let mut began = baseline();
    assert!(began.begin(&1).is_none());
    read(&mut began, 2, &[8; 4]);
    assert_eq!(baseline_bytes(began), Err(MapFault::Unexpected));
    let mut ended = baseline();
    ended.end(&1, None, Some(&[8; 4]));
    assert_eq!(baseline_bytes(ended), Err(MapFault::Unexpected));
}

#[test]
fn baseline_rejects_stale_owner_short_read_and_incomplete_map() {
    let mut stale = baseline();
    let old = baseline().begin(&2).unwrap();
    assert!(stale.begin(&2).is_some());
    stale.end(&2, Some(&old), Some(&[8; 4]));
    assert_eq!(baseline_bytes(stale), Err(MapFault::Owner));

    let mut short = baseline();
    read(&mut short, 3, &[9; 7]);
    assert_eq!(baseline_bytes(short), Err(MapFault::Length));

    let mut incomplete = baseline();
    read(&mut incomplete, 2, &[8; 4]);
    assert_eq!(baseline_bytes(incomplete), Err(MapFault::Incomplete));
}

#[test]
fn reentry_faults_original_baseline() {
    let mut active = Some(baseline());
    assert_eq!(Active::require_vacant(&mut active), Err(MapFault::Busy));
    assert_eq!(baseline_bytes(active.take().unwrap()), Err(MapFault::Busy));
    assert_eq!(Active::require_vacant(&mut active), Ok(()));
}

#[test]
fn reentry_faults_original_measured() {
    let mut active = Some(measured());
    assert_eq!(Active::require_vacant(&mut active), Err(MapFault::Busy));
    let Active::Measured(tracker) = active.take().unwrap() else {
        panic!("expected measured tracker");
    };
    assert_eq!(tracker.finish(), Err(MapFault::Busy));
    assert_eq!(Active::require_vacant(&mut active), Ok(()));
}

#[test]
fn shared_scope_owner_matches_only_its_own_guard() {
    for active in [baseline(), measured()] {
        assert!(active.owner().same(&active.owner().share()));
        assert!(!active.owner().same(baseline().owner()));
        assert!(!active.owner().same(measured().owner()));
    }
}
