use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::object_api::disunity_presentation_revisions_address;
use crate::{DisunityResult, create_object, create_world, destroy_world, lock_store};

#[test]
fn presentation_revision_address_is_stable_and_tracks_world_mutations() {
    assert_eq!(
        unsafe { disunity_presentation_revisions_address(null_mut()) }.code,
        DisunityResult::invalid_argument().code
    );
    let address = revision_address();
    assert!(address.is_aligned());
    let mut store = lock_store();
    let before = revisions(address);
    let world = create_world(&mut store).unwrap();
    let after_attach = revisions(address);
    assert!(after_attach.iter().zip(before).all(|(&a, b)| a > b));
    create_object(&mut store, world).unwrap();
    let after_creation = revisions(address);
    assert!(after_creation[0] > after_attach[0]);
    destroy_world(&mut store, world).unwrap();
    let after_destroy = revisions(address);
    assert!(
        after_destroy
            .iter()
            .zip(after_creation)
            .all(|(&a, b)| a > b)
    );
    assert_eq!(revision_address(), address);
}

fn revision_address() -> *const AtomicU64 {
    let mut address = null();
    assert_eq!(
        unsafe { disunity_presentation_revisions_address(&mut address) }.code,
        0
    );
    assert!(!address.is_null());
    address.cast()
}

fn revisions(address: *const AtomicU64) -> [u64; 5] {
    std::array::from_fn(|i| unsafe { (*address.add(i)).load(Ordering::Acquire) })
}
