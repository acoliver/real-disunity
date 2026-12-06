use super::{GraphicsSnapshot, Reader, Section, SnapshotWrite, Sections, Wire, WireError, Writer};

pub(super) const SECTION: Section = Section::core(*b"CNVS", 1, write, read);

fn write(snapshot: &SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
    snapshot.canvas_unsupported_clips.write(out)
}

fn read(
    _: &Sections<'_>,
    snapshot: &mut GraphicsSnapshot,
    input: &mut Reader<'_>,
) -> Result<(), WireError> {
    snapshot.canvas_unsupported_clips = u32::read(input)?;
    Ok(())
}
