use super::{WireError, frame::Frame};

const VERSION: u32 = 30;
const WORK: [u8; 4] = *b"WORK";
const GLOB: [u8; 4] = *b"GLOB";

fn section(tag: [u8; 4], version: u16, bytes: &[u8]) -> Vec<u8> {
    [
        tag.as_slice(),
        &version.to_le_bytes(),
        &u32::try_from(bytes.len()).unwrap().to_le_bytes(),
        bytes,
    ]
    .concat()
}

fn envelope(sections: &[Vec<u8>]) -> Vec<u8> {
    let body = sections.concat();
    [
        b"DGSN",
        &VERSION.to_le_bytes()[..],
        &u32::try_from(body.len()).unwrap().to_le_bytes(),
        &body,
    ]
    .concat()
}

#[test]
fn frame_indexes_bounded_ranges_in_either_order() {
    let work = section(WORK, 1, &[1, 2, 3, 4]);
    let glob = section(GLOB, 1, &[0]);
    for (first, last) in [(work.clone(), glob.clone()), (glob, work)] {
        let bytes = envelope(&[
            section(*b"ZZZZ", 65_535, &[0xFF]),
            first,
            section(*b"ZZZY", 0, &[]),
            last,
        ]);
        let frame = Frame::parse(&bytes, VERSION).unwrap();
        assert_eq!(
            frame.require(WORK, 1).unwrap().take(4).unwrap(),
            &[1, 2, 3, 4]
        );
        let mut glob = frame.require(GLOB, 1).unwrap();
        assert_eq!(glob.take(1).unwrap(), &[0]);
        assert_eq!(glob.take(1).unwrap_err(), WireError::Truncated);
    }
}

#[test]
fn frame_reports_missing_and_unsupported_requested_tags() {
    let bytes = envelope(&[section(GLOB, 2, &[0])]);
    let frame = Frame::parse(&bytes, VERSION).unwrap();
    assert_eq!(
        frame.require(WORK, 1).unwrap_err(),
        WireError::MissingSection { tag: WORK }
    );
    assert_eq!(
        frame.require(GLOB, 1).unwrap_err(),
        WireError::UnsupportedSectionVersion {
            tag: GLOB,
            found: 2,
            supported: 1
        }
    );
}

#[test]
fn frame_rejects_duplicate_known_and_unknown_tags() {
    for tag in [WORK, *b"JUNK"] {
        let bytes = envelope(&[section(tag, 1, &[2]), section(tag, 2, &[])]);
        assert_eq!(
            Frame::parse(&bytes, VERSION).unwrap_err(),
            WireError::DuplicateSection { tag }
        );
    }
}

#[test]
fn frame_refuses_truncated_lengths_and_out_of_bounds_slices() {
    let work = section(WORK, 1, &[1, 2, 3, 4]);
    let bytes = envelope(std::slice::from_ref(&work));
    for end in 0..bytes.len() {
        assert_eq!(
            Frame::parse(&bytes[..end], VERSION).unwrap_err(),
            WireError::Truncated
        );
    }
    for end in 1..work.len() {
        let bytes = envelope(&[work[..end].to_vec()]);
        assert_eq!(
            Frame::parse(&bytes, VERSION).unwrap_err(),
            WireError::Truncated
        );
    }
    let mut bytes = bytes;
    bytes[18..22].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        Frame::parse(&bytes, VERSION).unwrap_err(),
        WireError::Truncated
    );
    bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        Frame::parse(&bytes, VERSION).unwrap_err(),
        WireError::TooLong
    );
}
