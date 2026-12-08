use std::{collections::BTreeMap, sync::Arc};

use super::{Reader, Wire, WireError, Writer, frame::Tag, sections};

const MARKER: [u8; 4] = *b"DGSD";
const VERSION: u32 = 1;
const MAX_ENTRIES: u32 = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeltaEntry<P = Vec<u8>> {
    Full {
        tag: Tag,
        version: u16,
        revision: u64,
        payload: P,
    },
    Same {
        tag: Tag,
        revision: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeltaFrame<P = Vec<u8>> {
    pub take_serial: u64,
    pub base_serial: u64,
    pub entries: Vec<DeltaEntry<P>>,
}

#[derive(Clone, Debug)]
pub struct CachedSection {
    pub version: u16,
    pub revision: u64,
    pub payload: Arc<[u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DeltaKind {
    #[error("delta frame base serial does not match the applied serial")]
    WrongSerial,
    #[error("malformed delta: {0}")]
    Malformed(#[from] WireError),
    #[error("unknown delta section {0:?}")]
    UnknownSection(Tag),
    #[error("delta contains a duplicate section")]
    DuplicateTag,
    #[error("delta references a section absent from the cache: {0:?}")]
    MissingBase(Tag),
    #[error("delta section revision differs from the cached revision: {0:?}")]
    RevisionMismatch(Tag),
    #[error("delta full section repeats its cached revision with different bytes: {0:?}")]
    UnchangedPayload(Tag),
}

impl DeltaFrame {
    pub fn decode(bytes: &[u8]) -> Result<Self, WireError> {
        let frame = parse(bytes)?;
        Ok(Self {
            take_serial: frame.take_serial,
            base_serial: frame.base_serial,
            entries: frame
                .entries
                .into_iter()
                .map(|entry| match entry {
                    DeltaEntry::Full {
                        tag,
                        version,
                        revision,
                        payload,
                    } => DeltaEntry::Full {
                        tag,
                        version,
                        revision,
                        payload: payload.to_vec(),
                    },
                    DeltaEntry::Same { tag, revision } => DeltaEntry::Same { tag, revision },
                })
                .collect(),
        })
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<DeltaFrame<&[u8]>, WireError> {
    let mut input = Reader::new(bytes);
    if input.take(MARKER.len())? != MARKER {
        return Err(WireError::BadMarker);
    }
    let version = u32::read(&mut input)?;
    if version != VERSION {
        return Err(WireError::UnknownVersion(version));
    }
    let take_serial = u64::read(&mut input)?;
    let base_serial = u64::read(&mut input)?;
    let count = input.count(MAX_ENTRIES)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(read_entry(&mut input)?);
    }
    input.finish()?;
    Ok(DeltaFrame {
        take_serial,
        base_serial,
        entries,
    })
}

fn read_entry<'a>(input: &mut Reader<'a>) -> Result<DeltaEntry<&'a [u8]>, WireError> {
    let tag = Tag::read(input)?;
    let kind = u8::read(input)?;
    let revision = u64::read(input)?;
    match kind {
        0 => {
            let version = u16::read(input)?;
            let length = input.count(super::MAX_SNAPSHOT_BYTES)?;
            Ok(DeltaEntry::Full {
                tag,
                version,
                revision,
                payload: input.take(length)?,
            })
        }
        1 => Ok(DeltaEntry::Same { tag, revision }),
        value => Err(WireError::UnknownTag(u32::from(value))),
    }
}

pub fn encode_delta(frame: &DeltaFrame) -> Result<Vec<u8>, WireError> {
    let mut out = start_frame(frame.take_serial, frame.base_serial, frame.entries.len())?;
    for entry in &frame.entries {
        match entry {
            DeltaEntry::Full {
                tag,
                version,
                revision,
                payload,
            } => {
                write_full(&mut out, *tag, *version, *revision, |out| {
                    out.raw(payload);
                    Ok(())
                })?;
            }
            DeltaEntry::Same { tag, revision } => write_same(&mut out, *tag, *revision)?,
        }
    }
    Ok(out.into_bytes())
}

pub(super) fn start_frame(take: u64, base: u64, count: usize) -> Result<Writer, WireError> {
    let mut out = Writer::new();
    out.raw(&MARKER);
    VERSION.write(&mut out)?;
    take.write(&mut out)?;
    base.write(&mut out)?;
    out.count(count, MAX_ENTRIES)?;
    Ok(out)
}

pub(super) fn write_full(
    out: &mut Writer,
    tag: Tag,
    version: u16,
    revision: u64,
    write: impl FnOnce(&mut Writer) -> Result<(), WireError>,
) -> Result<(), WireError> {
    tag.write(out)?;
    0_u8.write(out)?;
    revision.write(out)?;
    version.write(out)?;
    out.length_prefixed(super::MAX_SNAPSHOT_BYTES, write)
}

pub(super) fn write_same(out: &mut Writer, tag: Tag, revision: u64) -> Result<(), WireError> {
    tag.write(out)?;
    1_u8.write(out)?;
    revision.write(out)
}

pub fn apply_delta(
    bytes: &[u8],
    applied_serial: u64,
    cache: &mut BTreeMap<Tag, CachedSection>,
) -> Result<u64, DeltaKind> {
    let frame = parse(bytes)?;
    *cache = frame.reconcile(applied_serial, cache)?;
    Ok(frame.take_serial)
}

impl DeltaFrame<&[u8]> {
    pub(super) fn reconcile(
        &self,
        applied_serial: u64,
        cache: &BTreeMap<Tag, CachedSection>,
    ) -> Result<BTreeMap<Tag, CachedSection>, DeltaKind> {
        if self.take_serial == 0
            || (self.base_serial != 0
                && (self.base_serial != applied_serial || self.take_serial <= self.base_serial))
        {
            return Err(DeltaKind::WrongSerial);
        }
        let mut next = BTreeMap::new();
        for entry in &self.entries {
            let tag = match *entry {
                DeltaEntry::Full { tag, .. } | DeltaEntry::Same { tag, .. } => tag,
            };
            let version = sections::version(tag).ok_or(DeltaKind::UnknownSection(tag))?;
            if next.contains_key(&tag) {
                return Err(DeltaKind::DuplicateTag);
            }
            let previous = (self.base_serial != 0).then(|| cache.get(&tag)).flatten();
            next.insert(tag, entry.resolve(tag, version, previous)?);
        }
        Ok(next)
    }
}

impl DeltaEntry<&[u8]> {
    fn resolve(
        &self,
        tag: Tag,
        supported: u16,
        previous: Option<&CachedSection>,
    ) -> Result<CachedSection, DeltaKind> {
        match *self {
            Self::Same { revision, .. } => {
                let previous = previous.ok_or(DeltaKind::MissingBase(tag))?;
                if previous.revision != revision {
                    return Err(DeltaKind::RevisionMismatch(tag));
                }
                Ok(previous.clone())
            }
            Self::Full {
                version,
                revision,
                payload,
                ..
            } => {
                if version != supported {
                    return Err(WireError::UnsupportedSectionVersion {
                        tag,
                        found: version,
                        supported,
                    }
                    .into());
                }
                if let Some(previous) = previous
                    && previous.revision == revision
                    && previous.payload.as_ref() != payload
                {
                    return Err(DeltaKind::UnchangedPayload(tag));
                }
                Ok(CachedSection {
                    version,
                    revision,
                    payload: Arc::from(payload),
                })
            }
        }
    }
}
