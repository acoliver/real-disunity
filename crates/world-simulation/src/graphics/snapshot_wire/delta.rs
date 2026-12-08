use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use super::codec::Wire;
use super::{Reader, WireError, Writer};

const MARKER: [u8; 4] = *b"DGSD";
const VERSION: u32 = 1;
const MAX_ENTRIES: u32 = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeltaEntry {
    Full {
        tag: [u8; 4],
        version: u16,
        revision: u64,
        payload: Vec<u8>,
    },
    Same {
        tag: [u8; 4],
        revision: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeltaFrame {
    pub take_serial: u64,
    pub entries: Vec<DeltaEntry>,
}

#[derive(Clone, Debug)]
pub struct CachedSection {
    pub version: u16,
    pub revision: u64,
    pub payload: Arc<[u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeltaKind {
    #[error("delta frame serial does not follow the applied serial")]
    WrongSerial,
    #[error("delta contains a duplicate section")]
    DuplicateTag,
    #[error("delta references a section absent from the cache")]
    MissingBase([u8; 4]),
    #[error("delta section revision differs from the cached revision")]
    RevisionMismatch([u8; 4]),
    #[error("delta full section repeats its cached revision with different bytes")]
    UnchangedPayload([u8; 4]),
}

impl DeltaFrame {
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        let mut input = Reader::new(bytes);
        if input.take(4)? != MARKER {
            return Err(WireError::BadMarker);
        }
        let version = u32::read(&mut input)?;
        if version != VERSION {
            return Err(WireError::UnknownVersion(version));
        }
        let take_serial = u64::read(&mut input)?;
        let count = u32::read(&mut input)?;
        if count > MAX_ENTRIES {
            return Err(WireError::TooLong);
        }
        let mut entries = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let tag = <[u8; 4]>::read(&mut input)?;
            let kind = u8::read(&mut input)?;
            let revision = u64::read(&mut input)?;
            entries.push(match kind {
                0 => {
                    let version = u16::read(&mut input)?;
                    let length = u32::read(&mut input)? as usize;
                    let payload = input.take(length)?.to_vec();
                    DeltaEntry::Full {
                        tag,
                        version,
                        revision,
                        payload,
                    }
                }
                1 => DeltaEntry::Same { tag, revision },
                value => return Err(WireError::UnknownTag(u32::from(value))),
            });
        }
        if input.remaining() != 0 {
            return Err(WireError::TrailingBytes);
        }
        Ok(Self {
            take_serial,
            entries,
        })
    }
}

pub fn encode_delta(frame: &DeltaFrame) -> Result<Vec<u8>, WireError> {
    let mut out = Writer::new();
    out.raw(&MARKER);
    VERSION.write(&mut out)?;
    frame.take_serial.write(&mut out)?;
    u32::try_from(frame.entries.len())
        .map_err(|_| WireError::TooLong)?
        .write(&mut out)?;
    for entry in &frame.entries {
        match entry {
            DeltaEntry::Full {
                tag,
                version,
                revision,
                payload,
            } => {
                tag.write(&mut out)?;
                0_u8.write(&mut out)?;
                revision.write(&mut out)?;
                version.write(&mut out)?;
                u32::try_from(payload.len())
                    .map_err(|_| WireError::TooLong)?
                    .write(&mut out)?;
                out.raw(payload);
            }
            DeltaEntry::Same { tag, revision } => {
                tag.write(&mut out)?;
                1_u8.write(&mut out)?;
                revision.write(&mut out)?;
            }
        }
    }
    Ok(out.into_bytes())
}

pub fn apply_delta(
    bytes: &[u8],
    applied_serial: u64,
    cache: &mut BTreeMap<[u8; 4], CachedSection>,
) -> Result<u64, DeltaKind> {
    let frame = DeltaFrame::decode(bytes).map_err(|_| DeltaKind::WrongSerial)?;
    if frame.take_serial != applied_serial.saturating_add(1) {
        return Err(DeltaKind::WrongSerial);
    }
    let mut seen = BTreeSet::new();
    for entry in &frame.entries {
        let tag = match entry {
            DeltaEntry::Full { tag, .. } | DeltaEntry::Same { tag, .. } => tag,
        };
        if !seen.insert(*tag) {
            return Err(DeltaKind::DuplicateTag);
        }
        if let DeltaEntry::Same { tag, revision } = entry {
            let Some(current) = cache.get(tag) else {
                return Err(DeltaKind::MissingBase(*tag));
            };
            if current.revision != *revision {
                return Err(DeltaKind::RevisionMismatch(*tag));
            }
        }
        if let DeltaEntry::Full {
            tag,
            revision,
            payload,
            ..
        } = entry
            && let Some(current) = cache.get(tag)
            && current.revision == *revision
            && current.payload.as_ref() != payload
        {
            return Err(DeltaKind::UnchangedPayload(*tag));
        }
    }
    for entry in frame.entries {
        if let DeltaEntry::Full {
            tag,
            version,
            revision,
            payload,
        } = entry
        {
            cache.insert(
                tag,
                CachedSection {
                    version,
                    revision,
                    payload: Arc::from(payload),
                },
            );
        }
    }
    Ok(frame.take_serial)
}
