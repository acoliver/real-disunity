#[cfg(test)]
use std::ops::Range;

#[path = "atlas_writer.rs"]
mod atlas_writer;
#[path = "original_producer.rs"]
mod original_producer;

use self::atlas_writer::AuthoredAtlasDrawExpectation;
use super::atlas_writes;
use worldrunner_render_post::AttachmentLoad;
use worldrunner_render_post::contracts::{
    AccessMode as NativeAccessMode, BufferUseKind, CheckedView, NativeOperationKind,
    NativeOperationRow, NativeTrace, RasterId, TextureRange, UseKind,
};
use worldrunner_render_program::{offscreen::AdmittedRosterEntry, unity::offscreen::PairedAtlas};

const STAGING_SIZE: u64 = 2048;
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
    IncompleteTrace,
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
    WrongTextureUse,
    WrongBufferShape,
    WrongBufferRows,
    AdditionalStagingWrite(Occurrence, usize),
    WriterOccurrenceNotUnique,
    CopyOccurrenceNotUnique,
    WriterNotBeforeCopy,
    TraceRosterMismatch,
    MissingAuthoredWriter,
    DuplicateAuthoredWriter,
    WrongAuthoredWriterIndex,
    WrongAuthoredWriterIdentity,
    MissingOrderZeroReadback,
    WrongWriterKind,
    WrongAuthoredDraw,
    WrongLiveRasterFacts,
    WrongWriterVersion,
    WrongWriterPhysicalUse,
    DuplicateWriterPhysicalUse,
    WrongReadbackOccurrence,
    WriterHazard(atlas_writes::NativeError),
    WriterState(atlas_writes::NativeError),
}

/// Proves the typed operation from the original scoped trace against separately owned inputs.
/// Borrows the original staging buffer from the independently owned atlas bridge.
pub fn verify_original(
    trace: &NativeTrace,
    expected_source: &wgpu::Texture,
    writer_version: u32,
    atlas: &PairedAtlas,
) -> Result<Occurrence, Error> {
    let staging = atlas.buffer();
    if !trace.complete {
        return Err(Error::IncompleteTrace);
    }
    let mut designated = None;
    for (row_index, row) in trace.rows.iter().enumerate() {
        let role = row.texture_buffer_copy.as_ref().is_some_and(|copy| {
            copy.source.view.view().texture() == expected_source
                || copy.destination.buffer() == staging
        });
        if role {
            let is_readback = row.kind == NativeOperationKind::ReadbackTexture;
            if designated.is_some() {
                return Err(Error::DuplicateRole);
            }
            designated = Some((row_index, row, is_readback));
        }
    }
    let Some((designated_index, designated, is_readback)) = designated else {
        return Err(Error::MissingRole);
    };
    if !is_readback {
        return Err(Error::WrongWorkKind);
    }
    verify_readback(designated, expected_source, writer_version, staging)?;
    verify_all_staging_writes(trace, designated_index, staging)?;
    Ok(Occurrence {
        invocation: designated.invocation,
        operation: designated.ordinal,
    })
}

#[derive(Clone, Copy)]
pub(super) struct WriterSelection {
    pub index: usize,
    pub version: u32,
}

/// Joins admitted roles to the same authenticated native trace without projecting it.
/// Requires the actual checked draw to match the independently captured authored identity.
pub(super) fn verify_admitted_original(
    trace: &NativeTrace,
    roster: &[AdmittedRosterEntry],
    authored_writer: RasterId,
    writer: WriterSelection,
    draw_expectation: &AuthoredAtlasDrawExpectation,
    expected_source: &wgpu::Texture,
    atlas: &PairedAtlas,
) -> Result<Occurrence, Error> {
    let WriterSelection {
        index: writer_index,
        version: writer_version,
    } = writer;
    if !trace.complete {
        return Err(Error::IncompleteTrace);
    }
    verify_writer_identity(authored_writer, writer_index)?;
    let (writer_index, copy_index) =
        select_join_positions(&trace.rows, roster, authored_writer, writer_index)?;
    let writer_row = &trace.rows[writer_index];
    if writer_row.kind != NativeOperationKind::Draws {
        return Err(Error::WrongWriterKind);
    }
    let actual_draw = writer_row
        .single_checked_atlas_draw(authored_writer)
        .ok_or(Error::WrongAuthoredDraw)?;
    let checked_pipeline = actual_draw.checked_draw.pipeline_identity();
    if !atlas_writer::exact_draw_identity(
        &actual_draw.pipeline,
        &checked_pipeline,
        &draw_expectation.pipeline,
        actual_draw.atlas_ranges.as_ref(),
        &draw_expectation.attestation,
    ) {
        return Err(Error::WrongAuthoredDraw);
    }
    if writer_version != 1 {
        return Err(Error::WrongWriterVersion);
    }
    let writer_range = TextureRange::single(0, 0, wgpu::TextureAspect::All);
    let mut matching_writes = writer_row.textures.iter().enumerate().filter(|(_, usage)| {
        usage.view.view().texture() == expected_source
            && usage.view.range() == &writer_range
            && exact_writer_attachment(
                usage.access,
                NativeAccessMode::Write,
                usage.kind,
                UseKind::Attachment,
                usage.store,
            )
    });
    let (writer_access, selected_write) = matching_writes
        .next()
        .ok_or(Error::WrongWriterPhysicalUse)?;
    if matching_writes.next().is_some() {
        return Err(Error::DuplicateWriterPhysicalUse);
    }
    if selected_write.before.is_some()
        || selected_write.view.version() != 1
        || selected_write.kind != UseKind::Attachment
        || !selected_write.store
        || !verify_live_raster(
            writer_row,
            authored_writer,
            &selected_write.view,
            writer_version,
        )
    {
        return Err(Error::WrongLiveRasterFacts);
    }
    let writer = atlas_writes::Occurrence {
        invocation: writer_row.invocation,
        operation: writer_row.ordinal,
        access: writer_access,
    };
    let copy = verify_same_submit(
        trace,
        writer,
        &writer_range,
        writer_version,
        expected_source,
        atlas,
    )?;
    let copy_row = &trace.rows[copy_index];
    if copy.invocation != copy_row.invocation || copy.operation != copy_row.ordinal {
        return Err(Error::WrongReadbackOccurrence);
    }
    Ok(copy)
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

fn checked_views_match(left: &CheckedView, right: &CheckedView) -> [bool; 3] {
    [
        left.allocation() == right.allocation() && left.version() == right.version(),
        left.range() == right.range(),
        left.dimension() == right.dimension()
            && left.format() == right.format()
            && left.usage() == right.usage(),
    ]
}

fn verify_live_raster(
    row: &NativeOperationRow,
    authored_writer: RasterId,
    selected_write: &CheckedView,
    writer_version: u32,
) -> bool {
    let (load, store) = expected_clear_store();
    let color = match row.color_attachment(0) {
        None => SlotObservation::CollectionUnavailable,
        Some(None) => SlotObservation::SlotAbsent,
        Some(Some(attachment)) => SlotObservation::Present(ColorAttachment(
            [
                attachment.view.view().texture() == selected_write.view().texture(),
                attachment.view.range() == selected_write.range(),
                checked_views_match(attachment.view, selected_write)
                    .into_iter()
                    .all(|matches| matches),
            ],
            attachment.before,
            *attachment.load,
            *attachment.store,
            attachment.resolve.is_some(),
        )),
    };
    let exact_color_zero = exact_color_attachment(color, &load, &store);
    let depth = match row.depth_attachment() {
        None => DepthObservation::Unavailable,
        Some(None) => DepthObservation::Absent,
        Some(Some(_)) => DepthObservation::Present,
    };
    exact_live_raster(
        Some(row.raster_id()),
        row.raster_pass_id(),
        authored_writer,
        row.color_attachment_count(),
        exact_color_zero,
        depth,
        writer_version,
    )
}

fn expected_clear_store() -> (AttachmentLoad, wgpu::StoreOp) {
    (
        AttachmentLoad::ClearColor(wgpu::Color {
            r: 1.0,
            g: 1.0,
            b: 0.0,
            a: 1.0,
        }),
        wgpu::StoreOp::Store,
    )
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

/// Joins the separately authenticated writer to the original typed copy in this trace.
/// The writer occurrence, range, and version must come from the checked writer audit.
/// This join does not authenticate the writer's checked draw or creation descriptor.
pub(super) fn verify_same_submit(
    trace: &NativeTrace,
    writer: atlas_writes::Occurrence,
    writer_range: &TextureRange,
    writer_version: u32,
    expected_source: &wgpu::Texture,
    atlas: &PairedAtlas,
) -> Result<Occurrence, Error> {
    if !trace.complete {
        return Err(Error::IncompleteTrace);
    }
    atlas_writes::verify_native_trace(trace, writer, expected_source, writer_range)
        .map_err(Error::WriterHazard)?;
    atlas_writes::verify_native_writer_state(trace, writer, writer_version)
        .map_err(Error::WriterState)?;
    let copy = verify_original(trace, expected_source, writer_version, atlas)?;
    let row_positions = || {
        trace
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| (index, row.invocation, row.ordinal))
    };
    let writer_row = unique_row_position(row_positions(), writer.invocation, writer.operation)
        .ok_or(Error::WriterOccurrenceNotUnique)?;
    let copy_row = unique_row_position(row_positions(), copy.invocation, copy.operation)
        .ok_or(Error::CopyOccurrenceNotUnique)?;
    require_writer_precedes_copy(writer_row, copy_row)?;
    Ok(copy)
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

fn verify_readback(
    row: &worldrunner_render_post::contracts::NativeOperationRow,
    expected_source: &wgpu::Texture,
    writer_version: u32,
    staging: &wgpu::Buffer,
) -> Result<(), Error> {
    if row.kind != NativeOperationKind::ReadbackTexture {
        return Err(Error::WrongWorkKind);
    }
    let copy = row
        .texture_buffer_copy
        .as_ref()
        .ok_or(Error::WrongWorkKind)?;
    let source = &copy.source;
    let destination = &copy.destination;
    let bytes_per_row = copy.bytes_per_row;
    let rows_per_image = copy.rows_per_image;
    let source_texture = source.view.view().texture();
    if source_texture != expected_source {
        return Err(Error::WrongSource);
    }
    if source.view.dimension() != wgpu::TextureViewDimension::D2
        || source_texture.dimension() != wgpu::TextureDimension::D2
        || source_texture.format() != wgpu::TextureFormat::Rgba8UnormSrgb
        || source_texture.width() != 8
        || source_texture.height() != 8
        || source_texture.depth_or_array_layers() != 1
        || source_texture.mip_level_count() != 1
        || source_texture.sample_count() != 1
        || source.view.range().mips != (0..1)
        || source.view.range().layers != (0..1)
        || source.view.range().aspect != wgpu::TextureAspect::All
        || source.origin != [0, 0]
        || source.extent != [8, 8]
        || source.before.is_some()
        || !source_texture
            .usage()
            .contains(wgpu::TextureUsages::COPY_SRC)
        || source.view.format() != wgpu::TextureFormat::Rgba8UnormSrgb
    {
        return Err(Error::WrongTextureShape);
    }
    if source.view.version() != writer_version {
        return Err(Error::WrongSourceVersion);
    }
    if bytes_per_row != PITCH || rows_per_image != ROWS {
        return Err(Error::WrongPitch);
    }
    if row.textures.len() != 1
        || row.textures[0].view.view().texture() != expected_source
        || row.textures[0].access != NativeAccessMode::Read
        || row.textures[0].kind != UseKind::Copy
        || row.textures[0].before != Some(writer_version)
        || row.textures[0].view.version() != writer_version
        || row.textures[0].view.range().mips != (0..1)
        || row.textures[0].view.range().layers != (0..1)
        || row.textures[0].view.range().aspect != wgpu::TextureAspect::All
    {
        return Err(Error::WrongTextureUse);
    }
    if destination.buffer() != staging {
        return Err(Error::WrongDestination);
    }
    if destination.range() != (0..STAGING_SIZE)
        || destination.version() != 1
        || staging.size() != STAGING_SIZE
        || staging.usage() != (wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST)
        || row.staging.is_some()
    {
        return Err(Error::WrongBufferShape);
    }
    verify_buffer_rows(row, staging)
}

fn verify_buffer_rows(
    row: &worldrunner_render_post::contracts::NativeOperationRow,
    staging: &wgpu::Buffer,
) -> Result<(), Error> {
    if row.buffers.len() != ROWS as usize {
        return Err(Error::WrongBufferRows);
    }
    for (ordinal, usage) in row.buffers.iter().enumerate() {
        let start = u64::from(PITCH) * ordinal as u64;
        if usage.view.buffer() != staging
            || usage.view.range() != (start..start + ROW_BYTES)
            || usage.view.version() != 1
            || usage.before.is_some()
            || usage.access != NativeAccessMode::Write
            || usage.kind != BufferUseKind::Copy
        {
            return Err(Error::WrongBufferRows);
        }
    }
    Ok(())
}

fn verify_all_staging_writes(
    trace: &NativeTrace,
    designated_index: usize,
    staging: &wgpu::Buffer,
) -> Result<(), Error> {
    let writes = trace.rows.iter().enumerate().flat_map(|(row_index, row)| {
        row.buffers
            .iter()
            .enumerate()
            .filter(move |(_, usage)| {
                usage.view.buffer() == staging && usage.access != NativeAccessMode::Read
            })
            .map(move |(ordinal, _)| (row_index, ordinal))
    });
    if let Some((row_index, ordinal)) = first_write_outside_selected_row(writes, designated_index) {
        let row = &trace.rows[row_index];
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
    let Some((designated_index, operation)) = designated else {
        return Err(Error::MissingRole);
    };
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
    Ok(Occurrence {
        invocation: operation.invocation,
        operation: operation.ordinal,
    })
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

    #[test]
    fn adapter_binds_the_join_to_one_trace_and_the_moved_atlas_bridge() {
        // Typed bindings pin each function's argument types, order and result.
        type SameSubmit = fn(
            &NativeTrace,
            atlas_writes::Occurrence,
            &TextureRange,
            u32,
            &wgpu::Texture,
            &PairedAtlas,
        ) -> Result<Occurrence, Error>;
        type AdmittedOriginal = fn(
            &NativeTrace,
            &[AdmittedRosterEntry],
            RasterId,
            WriterSelection,
            &AuthoredAtlasDrawExpectation,
            &wgpu::Texture,
            &PairedAtlas,
        ) -> Result<Occurrence, Error>;
        std::hint::black_box(atlas_writer::asymmetric_draw);
        let _: SameSubmit = verify_same_submit;
        let _: AdmittedOriginal = verify_admitted_original;
    }
}

#[cfg(test)]
#[path = "tests/atlas_copy_provenance_roster.rs"]
mod roster_tests;

#[cfg(test)]
#[path = "tests/atlas_copy_provenance_live_raster.rs"]
mod live_raster_tests;
