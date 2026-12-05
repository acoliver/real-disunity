use std::fmt;

include!("src/base.rs");

#[derive(Debug)]
pub enum WireError {
    Truncated,
    BadMarker,
    UnknownVersion(u32),
    MissingSection {
        tag: [u8; 4],
    },
    UnsupportedSectionVersion {
        tag: [u8; 4],
        found: u16,
        supported: u16,
    },
    DuplicateSection {
        tag: [u8; 4],
    },
    TooLong,
    UnknownTag(u32),
    BadText,
    DuplicateKey,
    TrailingBytes,
}

impl fmt::Display for WireError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{self:?}")
    }
}

#[path = "production/codec.rs"]
mod codec;
use codec::{Reader, Wire};
const MARKER: [u8; 4] = *b"DGSN";
const MAX_SNAPSHOT_BYTES: u32 = 1 << 31;
#[path = "production/frame.rs"]
mod frame;

pub mod sections {
    pub mod alpha {
        include!("src/sections/alpha.rs");
    }
    pub mod beta {
        include!("src/sections/beta.rs");
    }
}

#[cfg(test)]
#[path = "tests/alpha.rs"]
mod alpha_test;
#[cfg(test)]
#[path = "tests/beta.rs"]
mod beta_test;

pub fn encode_frame(alpha: u32, beta: u32) -> Vec<u8> {
    let base = section(BASE_TAG, 1, &1_u32.to_le_bytes());
    let alpha = section(
        sections::alpha::TAG,
        1,
        &[1_u32.to_le_bytes(), alpha.to_le_bytes()].concat(),
    );
    let beta = section(
        sections::beta::TAG,
        1,
        &[1_u32.to_le_bytes(), beta.to_le_bytes()].concat(),
    );
    let body = [base, beta, alpha].concat();
    [
        b"DGSN".as_slice(),
        &WIRE_VERSION.to_le_bytes(),
        &u32::try_from(body.len()).unwrap().to_le_bytes(),
        &body,
    ]
    .concat()
}

fn section(tag: [u8; 4], version: u16, payload: &[u8]) -> Vec<u8> {
    [
        tag.as_slice(),
        &version.to_le_bytes(),
        &u32::try_from(payload.len()).unwrap().to_le_bytes(),
        payload,
    ]
    .concat()
}

pub fn read_column_u32(bytes: &[u8], tag: [u8; 4]) -> Result<u32, WireError> {
    let frame = frame::Frame::parse(bytes, WIRE_VERSION)?;
    let mut base = frame.require(BASE_TAG, 1)?;
    let rows = u32::read(&mut base)?;
    base.finish()?;
    let mut column = frame.require(tag, 1)?;
    if u32::read(&mut column)? != rows || rows != 1 {
        return Err(WireError::TooLong);
    }
    let value = u32::read(&mut column)?;
    column.finish()?;
    Ok(value)
}

#[cfg(test)]
mod merge_proof {
    #[test]
    fn merged_frame_decodes_both_optional_columns() {
        let bytes = crate::encode_frame(41, 73);
        assert_eq!(crate::sections::alpha::decode(&bytes), 41);
        assert_eq!(crate::sections::beta::decode(&bytes), 73);
    }

    #[test]
    fn feature_tags_are_distinct() {
        assert_ne!(crate::sections::alpha::TAG, crate::sections::beta::TAG);
    }

    #[test]
    fn production_frame_rejects_duplicate_feature_tag() {
        let left = crate::section(crate::sections::alpha::TAG, 1, &[0, 0, 0, 0]);
        let right = crate::section(crate::sections::beta::TAG, 1, &[0, 0, 0, 0]);
        let body = [left, right].concat();
        let bytes = [
            b"DGSN".as_slice(),
            &crate::WIRE_VERSION.to_le_bytes(),
            &u32::try_from(body.len()).unwrap().to_le_bytes(),
            &body,
        ]
        .concat();
        let result = crate::frame::Frame::parse(&bytes, crate::WIRE_VERSION);
        if crate::sections::alpha::TAG == crate::sections::beta::TAG {
            assert!(
                matches!(result, Err(crate::WireError::DuplicateSection { tag }) if tag == crate::sections::alpha::TAG)
            );
        } else {
            assert!(result.is_ok());
        }
    }
}
