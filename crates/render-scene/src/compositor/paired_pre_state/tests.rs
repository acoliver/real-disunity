use super::{Failure, Recording};

#[test]
fn paired_pre_returns_the_exact_only_copy() {
    let mut recording = Recording::armed();
    let copy = Box::new(17);
    let identity = std::ptr::from_ref(copy.as_ref());
    assert_eq!(recording.begin(), Ok(()));
    assert_eq!(recording.complete(copy), Ok(()));
    let returned = recording.finish().unwrap();
    assert_eq!(std::ptr::from_ref(returned.as_ref()), identity);
}

#[test]
fn paired_pre_distinguishes_missing_and_rejected() {
    assert_eq!(Recording::<()>::armed().finish(), Err(Failure::Missing));
    let mut recording = Recording::<()>::armed();
    assert_eq!(recording.begin(), Ok(()));
    recording.reject();
    assert_eq!(recording.finish(), Err(Failure::Rejected));
}

#[test]
fn paired_pre_repeated_observation_discards_the_first_copy() {
    let mut recording = Recording::armed();
    assert_eq!(recording.begin(), Ok(()));
    assert_eq!(recording.complete(0), Ok(()));
    assert_eq!(recording.begin(), Err(Failure::Repeated));
    assert_eq!(recording.finish(), Err(Failure::Repeated));
}

#[test]
fn paired_pre_reentry_cannot_complete_the_original_copy() {
    let mut recording = Recording::armed();
    assert_eq!(recording.begin(), Ok(()));
    assert_eq!(recording.begin(), Err(Failure::Repeated));
    assert_eq!(recording.complete(0), Err(Failure::Repeated));
    assert_eq!(recording.finish(), Err(Failure::Repeated));
}

#[test]
fn paired_pre_rejected_observation_cannot_be_rearmed_or_completed() {
    let mut recording = Recording::armed();
    assert_eq!(recording.begin(), Ok(()));
    recording.reject();
    assert_eq!(recording.begin(), Err(Failure::Rejected));
    assert_eq!(recording.complete(0), Err(Failure::Rejected));
    assert_eq!(recording.finish(), Err(Failure::Rejected));
}

#[test]
fn paired_pre_cannot_complete_a_copy_without_beginning() {
    let mut recording = Recording::armed();
    assert_eq!(recording.complete(0), Err(Failure::Rejected));
    assert_eq!(recording.finish(), Err(Failure::Rejected));
}
