use std::sync::{Arc, OnceLock};

use crate::unity::buffers::{BufferLayout, Kind, Member, ParamName};

use super::super::block_sources::{MemberKeys, member_key_builds};
use super::BlockLayout;

fn layout(size: i32) -> BufferLayout {
    BufferLayout {
        name: ParamName::Named("held".to_owned()),
        size,
        members: vec![Member {
            name: ParamName::Named("value".to_owned()),
            kind: Kind::Float,
            rows: 1,
            columns: 1,
            matrix: false,
            array_size: 0,
            offset: 0,
        }],
        structs: Vec::new(),
        editor_structs: Vec::new(),
    }
}

fn slot() -> BlockLayout {
    BlockLayout {
        neutral: std::sync::Mutex::new(None),
        keys: OnceLock::new(),
    }
}

#[test]
fn neutral_layout_is_held_per_min_len_without_replacing_the_first_layout() {
    let block = slot();
    let buffer = layout(16);
    let first = block.neutral(&buffer, 16).unwrap();
    let repeated = block.neutral(&buffer, 16).unwrap();
    let other = block.neutral(&buffer, 32).unwrap();
    let retained = block.neutral(&buffer, 16).unwrap();

    assert!(Arc::ptr_eq(&first, &repeated));
    assert!(!Arc::ptr_eq(&first, &other));
    assert!(Arc::ptr_eq(&first, &retained));
}

#[test]
fn a_refused_layout_is_rebuilt_and_reports_the_same_error() {
    let block = slot();
        let buffer = layout(16);
        let before = member_key_builds();
        let first = block
            .keys
            .get_or_init(|| Arc::new(MemberKeys::new(&buffer)));
        let second = block
            .keys
            .get_or_init(|| Arc::new(MemberKeys::new(&buffer)));

        assert!(Arc::ptr_eq(first, second));
        assert_eq!(member_key_builds() - before, 1);
    }
    let block = slot();
    let invalid = layout(-1);
    let first = block.neutral(&invalid, 0).unwrap_err();
    let second = block.neutral(&invalid, 0).unwrap_err();
    assert_eq!(first, second);
    assert!(block.neutral.lock().unwrap().is_none());
}


#[test]
fn member_keys_are_built_once_and_shared_by_two_packs() {
    let block = slot();
    let buffer = layout(16);
    let before = member_key_builds();
    let first = block.keys.get_or_init(|| Arc::new(MemberKeys::new(&buffer))).clone();
    let second = block.keys.get_or_init(|| Arc::new(MemberKeys::new(&buffer))).clone();

    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(member_key_builds() - before, 1);
}
