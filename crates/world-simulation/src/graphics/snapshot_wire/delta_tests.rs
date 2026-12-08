use super::delta::{DeltaEntry, DeltaFrame, DeltaKind, apply_delta, encode_delta};
use std::{collections::BTreeMap, sync::Arc};

const MATL: [u8; 4] = *b"MATL";
const REND: [u8; 4] = *b"REND";

fn full_frame(serial: u64, material_revision: u64, renderer_revision: u64) -> DeltaFrame {
    DeltaFrame {
        take_serial: serial,
        entries: vec![
            DeltaEntry::Full {
                tag: MATL,
                version: 1,
                revision: material_revision,
                payload: vec![1, 2],
            },
            DeltaEntry::Full {
                tag: REND,
                version: 1,
                revision: renderer_revision,
                payload: vec![3],
            },
        ],
    }
}

#[test]
fn initial_and_unchanged_frames_preserve_payload_and_arcs() {
    let first = full_frame(1, 4, 8);
    let encoded = encode_delta(&first).unwrap();
    let mut cache = BTreeMap::new();
    apply_delta(&encoded, 0, &mut cache).unwrap();
    let material = Arc::clone(&cache[&MATL].payload);
    let renderer = Arc::clone(&cache[&REND].payload);

    let unchanged = DeltaFrame {
        take_serial: 2,
        entries: vec![
            DeltaEntry::Same {
                tag: MATL,
                revision: 4,
            },
            DeltaEntry::Same {
                tag: REND,
                revision: 8,
            },
        ],
    };
    apply_delta(&encode_delta(&unchanged).unwrap(), 1, &mut cache).unwrap();

    assert!(Arc::ptr_eq(&material, &cache[&MATL].payload));
    assert!(Arc::ptr_eq(&renderer, &cache[&REND].payload));
    assert_eq!(cache[&MATL].revision, 4);
    assert_eq!(cache[&REND].revision, 8);
}

#[test]
fn changed_sections_replace_only_their_cached_arc() {
    let mut cache = BTreeMap::new();
    let first = encode_delta(&full_frame(1, 1, 1)).unwrap();
    apply_delta(&first, 0, &mut cache).unwrap();
    let material = Arc::clone(&cache[&MATL].payload);
    let renderer = Arc::clone(&cache[&REND].payload);
    let next = DeltaFrame {
        take_serial: 2,
        entries: vec![
            DeltaEntry::Full {
                tag: MATL,
                version: 1,
                revision: 2,
                payload: vec![9],
            },
            DeltaEntry::Same {
                tag: REND,
                revision: 1,
            },
        ],
    };
    apply_delta(&encode_delta(&next).unwrap(), 1, &mut cache).unwrap();
    assert!(!Arc::ptr_eq(&material, &cache[&MATL].payload));
    assert!(Arc::ptr_eq(&renderer, &cache[&REND].payload));
}

#[test]
fn missing_base_and_revision_mismatch_require_a_full_frame() {
    let same = DeltaFrame {
        take_serial: 2,
        entries: vec![DeltaEntry::Same {
            tag: MATL,
            revision: 4,
        }],
    };
    let mut empty = BTreeMap::new();
    assert_eq!(
        apply_delta(&encode_delta(&same).unwrap(), 1, &mut empty),
        Err(DeltaKind::MissingBase(MATL))
    );

    let mut cache = BTreeMap::new();
    apply_delta(&encode_delta(&full_frame(1, 3, 8)).unwrap(), 0, &mut cache).unwrap();
    assert_eq!(
        apply_delta(&encode_delta(&same).unwrap(), 1, &mut cache),
        Err(DeltaKind::RevisionMismatch(MATL))
    );
}

#[test]
fn malformed_same_entries_and_wrong_serial_are_rejected_without_mutation() {
    let mut cache = BTreeMap::new();
    apply_delta(&encode_delta(&full_frame(1, 4, 8)).unwrap(), 0, &mut cache).unwrap();
    let material = Arc::clone(&cache[&MATL].payload);
    let absent = DeltaFrame {
        take_serial: 2,
        entries: vec![DeltaEntry::Same {
            tag: *b"ZZZZ",
            revision: 1,
        }],
    };
    assert!(apply_delta(&encode_delta(&absent).unwrap(), 1, &mut cache).is_err());
    let valid = DeltaFrame {
        take_serial: 3,
        entries: vec![
            DeltaEntry::Same {
                tag: MATL,
                revision: 4,
            },
            DeltaEntry::Same {
                tag: REND,
                revision: 8,
            },
        ],
    };
    assert!(apply_delta(&encode_delta(&valid).unwrap(), 99, &mut cache).is_err());
    assert!(Arc::ptr_eq(&material, &cache[&MATL].payload));
}

#[test]
fn delta_decoder_rejects_trailing_and_truncated_bytes() {
    let bytes = encode_delta(&full_frame(1, 1, 1)).unwrap();
    assert!(DeltaFrame::decode(&bytes[..bytes.len() - 1]).is_err());
    let mut trailing = bytes;
    trailing.push(0);
    assert!(DeltaFrame::decode(&trailing).is_err());
}
