use super::*;

fn measured() -> Tracker<u8> {
    Tracker::new([(1, 4), (2, 4), (3, 8)]).unwrap()
}

fn read<const N: usize>(tracker: &mut Tracker<u8, N>, id: u8, bytes: &[u8]) {
    let owner = tracker.begin(&id).unwrap_or_else(Owner::new);
    tracker.end(&id, Some(&owner), Some(bytes));
}

#[test]
fn original_terminal_begin_precedes_auxiliary_maps_in_both_routes() {
    let mut baseline = Tracker::new([(2, 4), (3, 8)]).unwrap();
    let terminal = baseline.begin(&3).unwrap();
    assert_eq!(baseline.confirm_terminal_started(&3), Ok(()));
    read(&mut baseline, 2, &[2; 4]);
    baseline.end(&3, Some(&terminal), Some(&[3; 8]));
    assert_eq!(baseline.finish(), Ok([vec![2; 4], vec![3; 8]]));

    let mut measured = measured();
    let terminal = measured.begin(&3).unwrap();
    assert_eq!(measured.confirm_terminal_started(&3), Ok(()));
    read(&mut measured, 1, &[1; 4]);
    read(&mut measured, 2, &[2; 4]);
    measured.end(&3, Some(&terminal), Some(&[3; 8]));
    assert_eq!(measured.finish(), Ok([vec![1; 4], vec![2; 4], vec![3; 8]]));
}

#[test]
fn missing_begin_poison_survives_later_correct_maps() {
    let mut tracker = measured();
    assert_eq!(
        tracker.confirm_terminal_started(&3),
        Err(MapFault::Incomplete)
    );
    for (id, len) in [(1, 4), (2, 4), (3, 8)] {
        read(&mut tracker, id, &vec![0; len]);
    }
    assert_eq!(tracker.finish(), Err(MapFault::Incomplete));
}

#[test]
fn same_size_other_backing_and_auxiliary_backing_cannot_unlock() {
    for wrong in [2, 9] {
        let mut tracker = Tracker::new([(2, 8), (3, 8)]).unwrap();
        let _ = tracker.begin(&3).unwrap();
        assert_eq!(
            tracker.confirm_terminal_started(&wrong),
            Err(MapFault::Unexpected)
        );
        assert_eq!(
            tracker.confirm_terminal_started(&3),
            Err(MapFault::Unexpected)
        );
        assert_eq!(tracker.finish(), Err(MapFault::Unexpected));
    }
}

#[test]
fn prior_progress_or_callback_failure_cannot_unlock() {
    let mut auxiliary = measured();
    let _ = auxiliary.begin(&3).unwrap();
    let _ = auxiliary.begin(&1).unwrap();
    assert_eq!(
        auxiliary.confirm_terminal_started(&3),
        Err(MapFault::Incomplete)
    );
    assert_eq!(auxiliary.finish(), Err(MapFault::Incomplete));

    let mut completed = measured();
    read(&mut completed, 3, &[3; 8]);
    assert_eq!(
        completed.confirm_terminal_started(&3),
        Err(MapFault::Incomplete)
    );
    assert_eq!(completed.finish(), Err(MapFault::Incomplete));

    let mut failed = measured();
    let owner = failed.begin(&3).unwrap();
    failed.end(&3, Some(&owner), None);
    assert_eq!(failed.confirm_terminal_started(&3), Err(MapFault::Read));
    assert_eq!(failed.finish(), Err(MapFault::Read));
}
