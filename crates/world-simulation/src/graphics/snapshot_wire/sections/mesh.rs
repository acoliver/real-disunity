use super::{Reader, Section, SnapshotWrite, Wire, WireError, Writer};
use crate::graphics::RendererMesh;

pub(super) const SECTION: Section = Section::table(*b"MESH", 1, write);

fn write(snapshot: &SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
    let count = snapshot.renderers.iter().filter(|row| matches!(row.mesh, RendererMesh::Asset(_))).count();
    out.count(count, super::super::codec::MAX_ITEMS)?;
    for (index, row) in snapshot.renderers.iter().enumerate() {
        if let RendererMesh::Asset(asset) = row.mesh {
            u32::try_from(index).map_err(|_| WireError::TooLong)?.write(out)?;
            asset.write(out)?;
        }
    }
    Ok(())
}

pub(super) fn read(input: &mut Reader<'_>) -> Result<RendererMesh, WireError> {
    Ok(RendererMesh::Asset(u64::read(input)?))
}
