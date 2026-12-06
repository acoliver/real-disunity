use super::super::codec::MAX_ITEMS;
use super::{OffscreenWork, Reader, Section, SnapshotWrite, Wire, WireError, Writer};

pub(super) const SECTION: Section = Section::table(*b"LIST", 1, write);

fn is_list(work: &OffscreenWork) -> bool {
    matches!(work, OffscreenWork::CreateRendererList { .. } | OffscreenWork::DrawRendererList { .. })
}

fn write(snapshot: &SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
    let mut rows = snapshot.work.iter().filter(|work| is_list(work));
    out.count(snapshot.list_rows, MAX_ITEMS)?;
    if snapshot.list_rows == 0 { return Ok(()); }
    rows.try_for_each(|row| row.write(out))
}

pub(super) fn read(input: &mut Reader<'_>) -> Result<OffscreenWork, WireError> {
    let kind = u8::read(input)?;
    super::super::renderer_list_parts::read_renderer_list(kind, input)
}
