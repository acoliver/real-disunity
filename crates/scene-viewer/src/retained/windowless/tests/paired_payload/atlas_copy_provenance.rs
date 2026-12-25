#[cfg(test)]
use std::ops::Range;

#[path = "atlas_writer.rs"]
mod atlas_writer;
#[path = "original_producer.rs"]
mod original_producer;

use worldrunner_render_post::contracts::{NativeOperationKind, NativeOperationRow, RasterId};
use worldrunner_render_program::offscreen::AdmittedRosterEntry;

const ROW_BYTES: u64 = 32;
const PITCH: u32 = 256;
const ROWS: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Occurrence {
    pub invocation: u64,
    pub operation: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    MissingRole,
    DuplicateRole,
    WrongWorkKind,
    WrongPhysicalMipCount,
    WrongSampleCount,
    WrongCompiledSubresource,
    WrongSource,
    WrongDestination,
    WrongTextureShape,
    WrongSourceVersion,
    WrongPitch,
    WrongBufferRows,
    AdditionalStagingWrite(Occurrence, usize),
    WriterNotBeforeCopy,
    TraceRosterMismatch,
    MissingAuthoredWriter,
    DuplicateAuthoredWriter,
    WrongAuthoredWriterIndex,
    WrongAuthoredWriterIdentity,
    MissingOrderZeroReadback,
    WrongReadbackOccurrence,
}

trait TraceRowIdentity {
    fn invocation(&self) -> u64;
    fn ordinal(&self) -> usize;
    fn kind(&self) -> NativeOperationKind;
}

impl TraceRowIdentity for NativeOperationRow {
    fn invocation(&self) -> u64 {
        self.invocation
    }

    fn ordinal(&self) -> usize {
        self.ordinal
    }

    fn kind(&self) -> NativeOperationKind {
        self.kind
    }
}

fn verify_writer_identity(writer: RasterId, index: usize) -> Result<(), Error> {
    if writer.stage.name == "offscreen clear"
        && writer.stage.level == 0
        && u32::try_from(index).ok() == Some(writer.occurrence)
    {
        Ok(())
    } else {
        Err(Error::WrongAuthoredWriterIdentity)
    }
}
fn exact_writer_attachment<A: PartialEq + Copy, K: PartialEq + Copy>(
    access: A,
    write: A,
    kind: K,
    attachment: K,
    store: bool,
) -> bool {
    exact_write_access(access, write) && kind == attachment && store
}

fn exact_write_access<A: PartialEq + Copy>(access: A, write: A) -> bool {
    access == write
}

enum SlotObservation<T> {
    CollectionUnavailable,
    SlotAbsent,
    Present(T),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DepthObservation {
    Unavailable,
    Absent,
    Present,
}

struct ColorAttachment<L, S>([bool; 3], Option<u32>, L, S, bool);

fn exact_color_attachment<L: PartialEq, S: PartialEq>(
    attachment: SlotObservation<ColorAttachment<L, S>>,
    expected_load: &L,
    expected_store: &S,
) -> bool {
    let SlotObservation::Present(ColorAttachment(view_matches, before, load, store, has_resolve)) =
        attachment
    else {
        return false;
    };
    view_matches.into_iter().all(|matches| matches)
        && before.is_none()
        && &load == expected_load
        && &store == expected_store
        && !has_resolve
}

fn exact_live_raster<I: PartialEq + Copy>(
    row_id: Option<I>,
    pass_id: Option<I>,
    authored_id: I,
    color_count: Option<usize>,
    exact_color_zero: bool,
    depth: DepthObservation,
    writer_version: u32,
) -> bool {
    row_id == Some(authored_id)
        && pass_id == Some(authored_id)
        && color_count == Some(1)
        && exact_color_zero
        && depth == DepthObservation::Absent
        && writer_version == 1
}

fn select_join_positions<R: TraceRowIdentity>(
    rows: &[R],
    roster: &[AdmittedRosterEntry],
    authored_writer: RasterId,
    writer_index: usize,
) -> Result<(usize, usize), Error> {
    if rows.len() != roster.len() {
        return Err(Error::TraceRosterMismatch);
    }
    let invocation = rows.first().map(TraceRowIdentity::invocation);
    for (index, (row, entry)) in rows.iter().zip(roster).enumerate() {
        if entry.original_index != index
            || row.ordinal() != index
            || Some(row.invocation()) != invocation
            || row.kind() == NativeOperationKind::ReadbackBuffer
            || (entry.readback_order.is_some()
                != (row.kind() == NativeOperationKind::ReadbackTexture))
        {
            return Err(Error::TraceRosterMismatch);
        }
    }
    let mut writer_positions = roster
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.id == authored_writer);
    let (actual_writer_index, _) = writer_positions
        .next()
        .ok_or(Error::MissingAuthoredWriter)?;
    if writer_positions.next().is_some() {
        return Err(Error::DuplicateAuthoredWriter);
    }
    if actual_writer_index != writer_index {
        return Err(Error::WrongAuthoredWriterIndex);
    }
    let mut typed_readbacks = roster
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.readback_order.is_some());
    let (copy_index, copy_entry) = typed_readbacks
        .next()
        .ok_or(Error::MissingOrderZeroReadback)?;
    if typed_readbacks.next().is_some() {
        return Err(Error::TraceRosterMismatch);
    }
    if copy_entry.readback_order != Some(0) {
        return Err(Error::MissingOrderZeroReadback);
    }
    if copy_entry.id.stage.name != "offscreen readback"
        || copy_entry.id.stage.level != 0
        || u32::try_from(copy_index).ok() != Some(copy_entry.id.occurrence)
        || rows[copy_index].kind() != NativeOperationKind::ReadbackTexture
    {
        return Err(Error::WrongReadbackOccurrence);
    }
    Ok((actual_writer_index, copy_index))
}

fn unique_row_position(
    rows: impl Iterator<Item = (usize, u64, usize)>,
    invocation: u64,
    ordinal: usize,
) -> Option<usize> {
    let mut matches = rows
        .filter(|(_, row_invocation, row_ordinal)| {
            *row_invocation == invocation && *row_ordinal == ordinal
        })
        .map(|(index, _, _)| index);
    let position = matches.next()?;
    matches.next().is_none().then_some(position)
}

fn require_writer_precedes_copy(writer_row: usize, copy_row: usize) -> Result<(), Error> {
    if writer_row < copy_row {
        Ok(())
    } else {
        Err(Error::WriterNotBeforeCopy)
    }
}

fn first_write_outside_selected_row(
    mut writes: impl Iterator<Item = (usize, usize)>,
    designated_index: usize,
) -> Option<(usize, usize)> {
    writes.find(|(row_index, _)| *row_index != designated_index)
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkKind {
    ReadbackTexture,
    CopyTextureToBuffer,
    Other,
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuOperation {
    invocation: u64,
    ordinal: usize,
    kind: WorkKind,
    source: u8,
    source_storage: u8,
    destination: u8,
    destination_storage: u8,
    mip: u32,
    physical_mip_count: u32,
    sample_count: u32,
    compiled_mips: Range<u32>,
    compiled_layers: Range<u32>,
    compiled_aspect: u8,
    extent: [u32; 3],
    pitch: u32,
    rows_per_image: u32,
    source_version: u32,
    buffer_rows: Vec<CpuBufferRow>,
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct CpuBufferRow {
    range: Range<u64>,
    version: u32,
    copy_write: bool,
    writable: bool,
}

#[cfg(test)]
fn verify_cpu_roster(operations: &[CpuOperation]) -> Result<Occurrence, Error> {
    let (designated_index, operation) = select_cpu_readback(operations)?;
    verify_cpu_readback(operation)?;
    verify_no_additional_staging_writes(operations, designated_index)?;
    Ok(Occurrence {
        invocation: operation.invocation,
        operation: operation.ordinal,
    })
}

#[cfg(test)]
fn select_cpu_readback(operations: &[CpuOperation]) -> Result<(usize, &CpuOperation), Error> {
    let mut designated = None;
    for (index, operation) in operations.iter().enumerate() {
        if matches!(
            operation.kind,
            WorkKind::ReadbackTexture | WorkKind::CopyTextureToBuffer
        ) && (operation.source == 1 || operation.destination == 2)
        {
            if designated.is_some() {
                return Err(Error::DuplicateRole);
            }
            designated = Some((index, operation));
        }
    }
    designated.ok_or(Error::MissingRole)
}

#[cfg(test)]
fn verify_cpu_readback(operation: &CpuOperation) -> Result<(), Error> {
    if operation.kind != WorkKind::ReadbackTexture {
        return Err(Error::WrongWorkKind);
    }
    if operation.source != 1 {
        return Err(Error::WrongSource);
    }
    if operation.destination != 2 {
        return Err(Error::WrongDestination);
    }
    if operation.mip != 0 || operation.extent != [8, 8, 1] {
        return Err(Error::WrongTextureShape);
    }
    if operation.physical_mip_count != 1 {
        return Err(Error::WrongPhysicalMipCount);
    }
    if operation.sample_count != 1 {
        return Err(Error::WrongSampleCount);
    }
    if operation.compiled_mips != (0..1)
        || operation.compiled_layers != (0..1)
        || operation.compiled_aspect != 0
    {
        return Err(Error::WrongCompiledSubresource);
    }
    if operation.source_version != 4 {
        return Err(Error::WrongSourceVersion);
    }
    if operation.pitch != PITCH || operation.rows_per_image != ROWS {
        return Err(Error::WrongPitch);
    }
    if operation.buffer_rows.len() != ROWS as usize
        || operation
            .buffer_rows
            .iter()
            .enumerate()
            .any(|(index, row)| {
                row.range
                    != (u64::from(PITCH) * index as u64
                        ..u64::from(PITCH) * index as u64 + ROW_BYTES)
                    || row.version != 1
                    || !row.copy_write
                    || !row.writable
            })
    {
        return Err(Error::WrongBufferRows);
    }
    Ok(())
}

#[cfg(test)]
fn verify_no_additional_staging_writes(
    operations: &[CpuOperation],
    designated_index: usize,
) -> Result<(), Error> {
    let writes = operations.iter().enumerate().flat_map(|(row_index, row)| {
        row.buffer_rows
            .iter()
            .enumerate()
            .filter(move |(_, usage)| row.destination_storage == 2 && usage.writable)
            .map(move |(ordinal, _)| (row_index, ordinal))
    });
    if let Some((row_index, ordinal)) = first_write_outside_selected_row(writes, designated_index) {
        let row = &operations[row_index];
        return Err(Error::AdditionalStagingWrite(
            Occurrence {
                invocation: row.invocation,
                operation: row.ordinal,
            },
            ordinal,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected_rows() -> Vec<CpuBufferRow> {
        (0..ROWS as usize)
            .map(|index| CpuBufferRow {
                range: (u64::from(PITCH) * index as u64
                    ..u64::from(PITCH) * index as u64 + ROW_BYTES),
                version: 1,
                copy_write: true,
                writable: true,
            })
            .collect()
    }

    fn readback() -> CpuOperation {
        CpuOperation {
            invocation: 17,
            ordinal: 3,
            kind: WorkKind::ReadbackTexture,
            source: 1,
            source_storage: 1,
            destination: 2,
            destination_storage: 2,
            mip: 0,
            physical_mip_count: 1,
            sample_count: 1,
            compiled_mips: 0..1,
            compiled_layers: 0..1,
            compiled_aspect: 0,
            extent: [8, 8, 1],
            pitch: PITCH,
            rows_per_image: ROWS,
            source_version: 4,
            buffer_rows: expected_rows(),
        }
    }

    fn check(operation: CpuOperation) -> Result<Occurrence, Error> {
        verify_cpu_roster(&[operation])
    }

    #[test]
    fn accepts_unique_exact_readback_role_and_keeps_its_occurrence() {
        assert_eq!(
            check(readback()),
            Ok(Occurrence {
                invocation: 17,
                operation: 3,
            })
        );
    }

    #[test]
    fn rejects_copy_to_buffer_with_identical_endpoints() {
        let mut operation = readback();
        operation.kind = WorkKind::CopyTextureToBuffer;
        assert_eq!(check(operation), Err(Error::WrongWorkKind));
    }

    #[test]
    fn rejects_missing_duplicate_and_wrong_source_or_destination() {
        assert_eq!(verify_cpu_roster(&[]), Err(Error::MissingRole));
        assert_eq!(
            verify_cpu_roster(&[readback(), readback()]),
            Err(Error::DuplicateRole)
        );
        let mut operation = readback();
        operation.source = 9;
        assert_eq!(check(operation), Err(Error::WrongSource));
        let mut operation = readback();
        operation.destination = 9;
        assert_eq!(check(operation), Err(Error::WrongDestination));
    }

    #[test]
    fn rejects_replacement_handles_from_the_same_storage_slot() {
        let mut substituted = readback();
        substituted.source = 9;
        substituted.destination = 9;
        assert_eq!(
            (substituted.source_storage, substituted.destination_storage),
            (1, 2)
        );
        assert_eq!(check(substituted), Err(Error::MissingRole));
    }

    #[test]
    fn rejects_wrong_mip_extent_pitch_rows_and_writer_version() {
        for (field, expected) in [
            (0, Error::WrongTextureShape),
            (1, Error::WrongTextureShape),
            (2, Error::WrongTextureShape),
            (3, Error::WrongPitch),
            (4, Error::WrongPitch),
        ] {
            let mut operation = readback();
            match field {
                0 => operation.mip = 1,
                1 => operation.extent = [7, 8, 1],
                2 => operation.extent = [8, 8, 2],
                3 => operation.pitch = 512,
                _ => operation.rows_per_image = 7,
            }
            assert_eq!(check(operation), Err(expected));
        }
        let mut operation = readback();
        operation.source_version = 3;
        assert_eq!(check(operation), Err(Error::WrongSourceVersion));
    }

    #[test]
    fn rejects_wrong_physical_descriptor_and_compiled_subresource() {
        let mut operation = readback();
        operation.physical_mip_count = 2;
        assert_eq!(check(operation), Err(Error::WrongPhysicalMipCount));
        let mut operation = readback();
        operation.sample_count = 4;
        assert_eq!(check(operation), Err(Error::WrongSampleCount));
        for field in 0..3 {
            let mut operation = readback();
            match field {
                0 => operation.compiled_mips = 1..2,
                1 => operation.compiled_layers = 1..2,
                _ => operation.compiled_aspect = 1,
            }
            assert_eq!(check(operation), Err(Error::WrongCompiledSubresource));
        }
    }

    #[test]
    fn rejects_missing_duplicate_reordered_and_wrong_version_buffer_rows() {
        let mut operation = readback();
        operation.buffer_rows.pop();
        assert_eq!(check(operation), Err(Error::WrongBufferRows));
        let mut operation = readback();
        operation.buffer_rows[2] = operation.buffer_rows[1].clone();
        assert_eq!(check(operation), Err(Error::WrongBufferRows));
        let mut operation = readback();
        operation.buffer_rows.swap(2, 3);
        assert_eq!(check(operation), Err(Error::WrongBufferRows));
        let mut operation = readback();
        operation.buffer_rows[4].version = 2;
        assert_eq!(check(operation), Err(Error::WrongBufferRows));
        let mut operation = readback();
        operation.buffer_rows[4].copy_write = false;
        assert_eq!(check(operation), Err(Error::WrongBufferRows));
    }

    #[test]
    fn preserves_other_operations_in_the_roster() {
        let mut extra = readback();
        extra.invocation = 18;
        extra.ordinal = 0;
        extra.kind = WorkKind::Other;
        extra.buffer_rows.clear();
        let designated = readback();
        assert_eq!(
            verify_cpu_roster(&[extra, designated]),
            Ok(Occurrence {
                invocation: 17,
                operation: 3,
            })
        );
    }

    #[test]
    fn rejects_other_staging_writes_but_keeps_read_only_observations() {
        let mut other = readback();
        other.invocation = 18;
        other.ordinal = 0;
        other.kind = WorkKind::Other;
        other.buffer_rows = vec![CpuBufferRow {
            range: 1900..1920,
            version: 1,
            copy_write: false,
            writable: true,
        }];
        assert_eq!(
            verify_cpu_roster(&[readback(), other.clone()]),
            Err(Error::AdditionalStagingWrite(
                Occurrence {
                    invocation: 18,
                    operation: 0,
                },
                0,
            ))
        );
        other.buffer_rows[0].writable = false;
        assert!(verify_cpu_roster(&[readback(), other]).is_ok());
    }

    #[test]
    fn rejects_foreign_same_scalar_occurrence_writing_staging_padding() {
        let mut foreign = readback();
        foreign.kind = WorkKind::Other;
        foreign.buffer_rows = vec![CpuBufferRow {
            range: 1900..1920,
            version: 1,
            copy_write: false,
            writable: true,
        }];
        assert_eq!(
            verify_cpu_roster(&[readback(), foreign]),
            Err(Error::AdditionalStagingWrite(
                Occurrence {
                    invocation: 17,
                    operation: 3
                },
                0
            ))
        );
    }

    #[test]
    fn orders_rows_by_trace_position_across_distinct_invocations() {
        let rows = [(0, 17, 8), (1, 21, 0)];
        let writer = unique_row_position(rows.into_iter(), 17, 8).unwrap();
        let copy = unique_row_position(rows.into_iter(), 21, 0).unwrap();
        assert_eq!(require_writer_precedes_copy(writer, copy), Ok(()));

        let reversed = [(0, 21, 0), (1, 17, 8)];
        let writer = unique_row_position(reversed.into_iter(), 17, 8).unwrap();
        let copy = unique_row_position(reversed.into_iter(), 21, 0).unwrap();
        assert_eq!(
            require_writer_precedes_copy(writer, copy),
            Err(Error::WriterNotBeforeCopy)
        );
    }

    #[test]
    fn rejects_ambiguous_trace_row_identity() {
        let rows = [(0, 17, 8), (1, 17, 8)];
        assert_eq!(unique_row_position(rows.into_iter(), 17, 8), None);
    }
}

#[cfg(test)]
#[path = "tests/atlas_copy_provenance_roster.rs"]
mod roster_tests;

#[cfg(test)]
#[path = "tests/atlas_copy_provenance_live_raster.rs"]
mod live_raster_tests;
