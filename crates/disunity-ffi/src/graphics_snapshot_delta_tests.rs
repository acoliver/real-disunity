use super::*;
use snapshot_wire::{DeltaEntry, DeltaFrame, DeltaKind, SnapshotCache};

fn bytes(world: u64, serial: u64) -> Vec<u8> {
    let mut length = 0;
    assert_eq!(
        unsafe { disunity_graphics_snapshot(world, serial, std::ptr::null_mut(), 0, &mut length) }
            .code,
        0
    );
    let mut buffer = vec![0; length as usize];
    assert_eq!(
        unsafe {
            disunity_graphics_snapshot(world, serial, buffer.as_mut_ptr(), length, &mut length)
        }
        .code,
        0
    );
    buffer.truncate(length as usize);
    buffer
}

#[test]
fn missing_base_and_refused_delivery_send_complete_frames() {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let first = DeltaFrame::decode(&bytes(world, 42)).unwrap();
    assert_eq!(first.base_serial, 0);
    let refused = DeltaFrame::decode(&bytes(world, first.take_serial)).unwrap();
    assert_eq!(refused.base_serial, first.take_serial);
    let mut cache = SnapshotCache::default();
    let repaired = bytes(world, first.take_serial);
    let frame = DeltaFrame::decode(&repaired).unwrap();
    assert_eq!(frame.base_serial, 0);
    assert!(frame.take_serial > refused.take_serial);
    cache.apply(&repaired).unwrap();
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn skipped_size_query_cannot_be_used_as_a_base() {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let first = DeltaFrame::decode(&bytes(world, COMPLETE_TAKE)).unwrap();
    let mut length = 0;
    assert_eq!(
        unsafe {
            disunity_graphics_snapshot(
                world,
                first.take_serial,
                std::ptr::null_mut(),
                0,
                &mut length,
            )
        }
        .code,
        0
    );
    let mut advance = std::mem::MaybeUninit::uninit();
    assert_eq!(
        unsafe { crate::scheduling::disunity_world_advance(world, 1, 60, advance.as_mut_ptr()) }
            .code,
        0
    );
    let next = DeltaFrame::decode(&bytes(world, first.take_serial + 1)).unwrap();
    assert_eq!(next.base_serial, 0);
    assert!(next.take_serial > first.take_serial + 1);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn mismatch_refetch_reencodes_the_frozen_take() {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let first = bytes(world, COMPLETE_TAKE);
    let mut cache = SnapshotCache::default();
    let expected = cache.apply(&first).unwrap();
    let next = DeltaFrame::decode(&bytes(world, cache.serial())).unwrap();
    let mut mismatch = next.clone();
    let same = mismatch
        .entries
        .iter_mut()
        .find(|entry| matches!(entry, DeltaEntry::Same { tag, .. } if tag == b"MATL"))
        .unwrap();
    let DeltaEntry::Same { revision, .. } = same else {
        unreachable!()
    };
    *revision += 1;
    assert_eq!(
        cache.apply(&snapshot_wire::encode_delta(&mismatch).unwrap()),
        Err(DeltaKind::RevisionMismatch(*b"MATL"))
    );
    let recovered = bytes(world, COMPLETE_TAKE);
    let frame = DeltaFrame::decode(&recovered).unwrap();
    assert_eq!(frame.base_serial, 0);
    assert_eq!(frame.take_serial, next.take_serial);
    assert_eq!(cache.apply(&recovered).unwrap(), expected);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}

#[test]
fn zero_serial_bytes_match_the_full_encoder() {
    let world = crate::store::create_world(&mut crate::lock_store()).unwrap();
    let expected = {
        let mut store = crate::lock_store();
        let native = &mut store.session_mut(world).unwrap().native;
        snapshot_wire::encode(&GraphicsSnapshot::take(native).unwrap()).unwrap()
    };
    assert_eq!(bytes(world, 0), expected);
    crate::store::destroy_world(&mut crate::lock_store(), world).unwrap();
}
