use super::{GraphicsSnapshot, Reader, Section, SnapshotWrite, Sections, Wire, WireError, Writer};

pub(super) const SECTION: Section = Section::core(*b"SETS", 1, write, read);

fn write(snapshot: &SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
    snapshot.renderer_sets.write(out)?;
    snapshot.record_sets.write(out)?;
    snapshot.skinned_not_drawn.write(out)
}

fn read(
    _: &Sections<'_>,
    snapshot: &mut GraphicsSnapshot,
    input: &mut Reader<'_>,
) -> Result<(), WireError> {
    snapshot.renderer_sets = Wire::read(input)?;
    snapshot.record_sets = Wire::read(input)?;
    snapshot.skinned_not_drawn = u32::read(input)?;
    Ok(())
}
