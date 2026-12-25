//! The archive parser's errors, and which one wins when an archive has two faults.
use super::*;
use crate::test_support::{ZipSpec, build_zip};

fn zip_central_offset(bytes: &[u8]) -> usize {
    bytes
        .windows(4)
        .position(|window| window == CENTRAL_DIRECTORY_ENTRY.to_le_bytes())
        .unwrap()
}

fn simple_zip_entry() -> Vec<u8> {
    build_zip(&[ZipSpec::stored("file.txt", b"data")])
}

#[test]
fn parse_entry_reports_header_and_field_errors_in_order() {
    let limits = ZipLimits::default();
    let mut bytes = simple_zip_entry();
    let central = zip_central_offset(&bytes);
    bytes[central..central + 4].copy_from_slice(&0_u32.to_le_bytes());
    bytes[central + 8..central + 10].copy_from_slice(&1_u16.to_le_bytes());
    assert!(matches!(
        parse_entry(&bytes[central..], 0, bytes.len() - central, &limits),
        Err(SourceError::InvalidData(message)) if message == "bad central directory signature"
    ));

    let mut bytes = simple_zip_entry();
    let central = zip_central_offset(&bytes);
    bytes[central + 34..central + 36].copy_from_slice(&1_u16.to_le_bytes());
    bytes[central + 8..central + 10].copy_from_slice(&1_u16.to_le_bytes());
    assert!(matches!(
        parse_entry(&bytes[central..], 0, bytes.len() - central, &limits),
        Err(SourceError::Unsupported("multi-disk archive"))
    ));

    let mut bytes = simple_zip_entry();
    let central = zip_central_offset(&bytes);
    bytes[central + 8..central + 10].copy_from_slice(&1_u16.to_le_bytes());
    bytes[central + 10..central + 12].copy_from_slice(&99_u16.to_le_bytes());
    assert!(matches!(
        parse_entry(&bytes[central..], 0, bytes.len() - central, &limits),
        Err(SourceError::Unsupported("encrypted entry"))
    ));

    let mut bytes = simple_zip_entry();
    let central = zip_central_offset(&bytes);
    bytes[central + 10..central + 12].copy_from_slice(&99_u16.to_le_bytes());
    assert!(matches!(
        parse_entry(&bytes[central..], 0, bytes.len() - central, &limits),
        Err(SourceError::Unsupported("compression method"))
    ));
}

#[test]
fn parse_entry_reports_extent_name_and_zip64_errors() {
    let limits = ZipLimits::default();
    let mut bytes = simple_zip_entry();
    let central = zip_central_offset(&bytes);
    bytes[central + 20..central + 24].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(
        parse_entry(&bytes[central..], 0, bytes.len() - central, &limits),
        Err(SourceError::Unsupported("ZIP64 entry"))
    ));

    let bytes = simple_zip_entry();
    let central = zip_central_offset(&bytes);
    let directory_end = bytes.len() - EOCD_LENGTH;
    assert!(matches!(
        parse_entry(&bytes[central..], 0, directory_end - central - 1, &limits),
        Err(SourceError::InvalidData(message))
            if message == "central directory entry extends past the central directory"
    ));

    let mut bytes = simple_zip_entry();
    let central = zip_central_offset(&bytes);
    bytes[central + CENTRAL_HEADER_LENGTH] = 0xff;
    assert!(matches!(
        parse_entry(&bytes[central..], 0, bytes.len() - central, &limits),
        Err(SourceError::InvalidData(message)) if message == "entry name is not UTF-8"
    ));

    let bytes = build_zip(&[ZipSpec::stored("../evil.txt", b"data")]);
    let central = zip_central_offset(&bytes);
    assert!(matches!(
        parse_entry(&bytes[central..], 0, bytes.len() - central, &limits),
        Err(SourceError::InvalidData(message))
            if message == "entry name \"../evil.txt\" escapes the root"
    ));
}

#[test]
fn parse_entry_skips_root_and_enforces_entry_size_limit() {
    let limits = ZipLimits::default();
    let mut bytes = simple_zip_entry();
    let central = zip_central_offset(&bytes);
    bytes[central + 28..central + 30].copy_from_slice(&0_u16.to_le_bytes());
    assert!(
        parse_entry(&bytes[central..], 0, bytes.len() - central, &limits)
            .unwrap()
            .0
            .is_none()
    );

    let bytes = simple_zip_entry();
    let central = zip_central_offset(&bytes);
    let restricted = ZipLimits {
        max_entry_bytes: 3,
        ..limits
    };
    assert!(matches!(
        parse_entry(&bytes[central..], 0, bytes.len() - central, &restricted),
        Err(SourceError::LimitExceeded("entry bytes"))
    ));
}

#[test]
fn parse_entry_reports_truncated_header_and_name() {
    let limits = ZipLimits::default();
    assert!(matches!(
        parse_entry(&[], 0, 0, &limits),
        Err(SourceError::InvalidData(message)) if message == "truncated central directory entry"
    ));

    let bytes = simple_zip_entry();
    let central = zip_central_offset(&bytes);
    assert!(matches!(
        parse_entry(&bytes[central..central + CENTRAL_HEADER_LENGTH], 0, CENTRAL_HEADER_LENGTH + 8, &limits),
        Err(SourceError::InvalidData(message))
            if message == "truncated central directory entry name"
    ));
}

#[test]
fn end_record_reports_missing_record() {
    let bytes = vec![0_u8; EOCD_LENGTH];
    assert!(matches!(
        read_end_record(&mut std::io::Cursor::new(bytes.clone()), u64::try_from(bytes.len()).unwrap()),
        Err(SourceError::InvalidData(message)) if message == "end of central directory not found"
    ));
}

fn end_record_error(edits: &[(usize, u16)]) -> SourceError {
    let mut bytes = simple_zip_entry();
    let record = bytes.len() - EOCD_LENGTH;
    for &(offset, value) in edits {
        bytes[record + offset..record + offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    let length = u64::try_from(bytes.len()).unwrap();
    read_end_record(&mut std::io::Cursor::new(bytes), length)
        .err()
        .unwrap()
}

#[test]
fn end_record_with_a_wrong_comment_length_is_not_found() {
    // The search only accepts a record whose comment ends at the file end, so this wins over the
    // disk number, which is wrong too.
    assert!(matches!(
        end_record_error(&[(4, 1), (20, 1)]),
        SourceError::InvalidData(message) if message == "end of central directory not found"
    ));
}

#[test]
fn end_record_reports_multi_disk_before_zip64() {
    assert!(matches!(
        end_record_error(&[(4, 1), (8, u16::MAX), (10, u16::MAX)]),
        SourceError::Unsupported("multi-disk archive")
    ));
    assert!(matches!(
        end_record_error(&[(8, u16::MAX), (10, u16::MAX)]),
        SourceError::Unsupported("ZIP64 archive")
    ));
}
