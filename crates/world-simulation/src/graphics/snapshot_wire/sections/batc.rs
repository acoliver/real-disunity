use super::{OffscreenWork, Reader, Section, SnapshotWrite, Wire, WireError, Writer};
use super::super::codec::MAX_ITEMS;
use crate::graphics::DrawBatch;

pub(super) const SECTION: Section = Section::table(*b"BATC", 1, write);

fn write(snapshot: &SnapshotWrite<'_>, out: &mut Writer) -> Result<(), WireError> {
    let count = snapshot.batch_rows;
    out.count(count, MAX_ITEMS)?;
    if count == 0 {
        return Ok(());
    }
    for work in &snapshot.work {
        if let OffscreenWork::DrawMeshBatch { mesh, material, submesh, pass, batch } = work {
            mesh.write(out)?;
            material.write(out)?;
            submesh.write(out)?;
            pass.write(out)?;
            batch.buffer.write(out)?;
            batch.offset.write(out)?;
            batch.size.write(out)?;
            batch.metadata.write(out)?;
            batch.visible.write(out)?;
            batch.pass_tags.write(out)?;
        }
    }
    Ok(())
}

pub(super) fn read(input: &mut Reader<'_>) -> Result<OffscreenWork, WireError> {
        let mesh = u64::read(input)?;
        let material = Wire::read(input)?;
        let submesh = u32::read(input)?;
        let pass = i32::read(input)?;
        let batch = DrawBatch {
            buffer: Wire::read(input)?,
            offset: Wire::read(input)?,
            size: Wire::read(input)?,
            metadata: Wire::read(input)?,
            visible: Wire::read(input)?,
            pass_tags: Wire::read(input)?,
            layer: 0,
            list: 0,
            split_visibility_mask: 0,
            flags: 0,
        };
    Ok(OffscreenWork::DrawMeshBatch { mesh, material, submesh, pass, batch })
}

pub(super) fn batch_count(work: &[OffscreenWork]) -> usize {
    work.iter().filter(|item| matches!(item, OffscreenWork::DrawMeshBatch { .. })).count()
}

pub(super) fn write_column<T: Wire>(
    snapshot: &SnapshotWrite<'_>,
    out: &mut Writer,
    value: impl Fn(&DrawBatch) -> T,
) -> Result<(), WireError> {
    let count = snapshot.batch_rows;
    out.count(count, MAX_ITEMS)?;
    if count == 0 {
        return Ok(());
    }
    for item in &snapshot.work {
        if let OffscreenWork::DrawMeshBatch { batch, .. } = item {
            value(batch).write(out)?;
        }
    }
    Ok(())
}

pub(super) fn apply_column<T: Wire>(
    input: &mut Reader<'_>,
    work: &mut [OffscreenWork],
    tag: [u8; 4],
    assign: impl Fn(&mut DrawBatch, T),
) -> Result<(), WireError> {
    let count = input.count(MAX_ITEMS)?;
    if count != batch_count(work) {
        return Err(WireError::ColumnCountMismatch { tag });
    }
    for item in work {
        if let OffscreenWork::DrawMeshBatch { batch, .. } = item {
            assign(batch, T::read(input)?);
        }
    }
    Ok(())
}
