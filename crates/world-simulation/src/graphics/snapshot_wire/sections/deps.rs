//! Required section capabilities, scoped to the owners a reader consumes.
use super::{REGISTRY, Reader, Section, SnapshotWrite, Tag, Wire, WireError, Writer};

pub(super) const SECTION: Section = Section::table(*b"DEPS", 1, write);
const MAX_LINKS: u32 = 1024;
const LINK_BYTES: usize = 8;

pub(super) struct Dependencies<'a>(&'a [u8]);

impl<'a> Dependencies<'a> {
    pub(super) fn read(mut input: Reader<'a>) -> Result<Self, WireError> {
        let count = input.count(MAX_LINKS)?;
        let pairs = input.take(count * LINK_BYTES)?;
        input.finish()?;
        Ok(Self(pairs))
    }

    pub(super) fn required_by(&self, tag: Tag) -> impl Iterator<Item = Tag> + '_ {
        self.0
            .as_chunks::<LINK_BYTES>()
            .0
            .iter()
            .filter_map(move |pair| {
                let (owner, required) = pair.split_at(4);
                if owner == tag { required.try_into().ok() } else { None }
            })
    }
}

fn write(_: &SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
    out.count(
        REGISTRY
            .iter()
            .filter(|section| section.owner().is_some())
            .count(),
        MAX_LINKS,
    )?;
    for section in REGISTRY {
        if let Some(owner) = section.owner() {
            (owner, section.tag).write(out)?;
        }
    }
    Ok(())
}
