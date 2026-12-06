use super::{OffscreenWork, Reader, Section, SnapshotWrite, WireError, Writer};
use crate::graphics::DrawBatch;

pub(super) const SECTION: Section = Section::batch_column(*b"BSPL", 1, write, apply);

fn write(snapshot: &SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
    super::batc::write_column(snapshot, out, |batch| batch.split_visibility_mask)
}

fn apply(input: &mut Reader<'_>, work: &mut [OffscreenWork]) -> Result<(), WireError> {
    super::batc::apply_column(input, work, SECTION.tag, |batch: &mut DrawBatch, value| {
        batch.split_visibility_mask = value;
    })
}
