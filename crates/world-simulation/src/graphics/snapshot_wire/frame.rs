//! The packed envelope and an index of borrowed payloads.
use super::{MARKER, MAX_SNAPSHOT_BYTES, Reader, Wire, WireError};

pub(super) type Tag = [u8; 4];
const SECTION_HEADER_BYTES: usize = 10;
const MAX_SECTIONS: usize = 1024;

#[derive(Debug)]
pub(super) struct Frame<'a>(Vec<Entry<'a>>);

#[derive(Debug)]
struct Entry<'a> {
    tag: Tag,
    version: u16,
    payload: &'a [u8],
}

impl<'a> Frame<'a> {
    pub(super) fn parse(bytes: &'a [u8], version: u32) -> Result<Self, WireError> {
        let mut input = body(bytes, version)?;
        let mut entries = Vec::with_capacity((input.remaining() / SECTION_HEADER_BYTES).min(32));
        while input.remaining() != 0 {
            if entries.len() == MAX_SECTIONS {
                return Err(WireError::TooLong);
            }
            let tag = Tag::read(&mut input)?;
            let version = u16::read(&mut input)?;
            let length = usize::try_from(u32::read(&mut input)?).map_err(|_| WireError::TooLong)?;
            entries.push(Entry {
                tag,
                version,
                payload: input.take(length)?,
            });
        }
        entries.sort_unstable_by_key(|entry| entry.tag);
        if let Some(pair) = entries.windows(2).find(|pair| pair[0].tag == pair[1].tag) {
            return Err(WireError::DuplicateSection { tag: pair[0].tag });
        }
        Ok(Self(entries))
    }

    pub(super) fn from_delta(
        sections: &'a std::collections::BTreeMap<Tag, super::CachedSection>,
    ) -> Self {
        Self(
            sections
                .iter()
                .map(|(&tag, section)| Entry {
                    tag,
                    version: section.version,
                    payload: &section.payload,
                })
                .collect(),
        )
    }

    pub(super) fn require(&self, tag: Tag, supported: u16) -> Result<Reader<'a>, WireError> {
        let index = self
            .0
            .binary_search_by_key(&tag, |entry| entry.tag)
            .map_err(|_| WireError::MissingSection { tag })?;
        let entry = &self.0[index];
        if entry.version != supported {
            return Err(WireError::UnsupportedSectionVersion {
                tag,
                found: entry.version,
                supported,
            });
        }
        Ok(Reader::new(entry.payload))
    }
}

pub(super) fn body(bytes: &[u8], version: u32) -> Result<Reader<'_>, WireError> {
    let mut input = Reader::new(bytes);
    if input.take(MARKER.len())? != MARKER {
        return Err(WireError::BadMarker);
    }
    let found = u32::read(&mut input)?;
    if found != version {
        return Err(WireError::UnknownVersion(found));
    }
    let length = u32::read(&mut input)?;
    if length > MAX_SNAPSHOT_BYTES {
        return Err(WireError::TooLong);
    }
    let length = usize::try_from(length).map_err(|_| WireError::TooLong)?;
    let bytes = input.take(length)?;
    if input.remaining() != 0 {
        return Err(WireError::TrailingBytes);
    }
    Ok(Reader::new(bytes))
}
