use std::collections::BTreeMap;
use std::mem::{Discriminant, discriminant};

use worldrunner_render_post::contracts::{
    AccessMode, BufferUseKind, BufferView, CheckedView, CompiledOperations, RasterId, TextureCopy,
    TypedOperation, TypedWork, UseKind,
};

use super::ObservationError;
use super::terminal_path::TerminalPath;

/// The producer freezes this before splicing diagnostics. Only admission can read the verified map.
pub(crate) struct TerminalCheck {
    ordinary: Vec<(RasterId, Discriminant<TypedWork>)>,
    pub(crate) original_to_admitted: Vec<usize>,
    diagnostics: BTreeMap<usize, Readback>,
    final_copy: Readback,
    path: TerminalPath,
}

impl TerminalCheck {
    pub(crate) fn freeze(
        screen: CheckedView,
        ordinary: &[TypedOperation],
        copy: &TypedOperation,
    ) -> Result<Self, String> {
        if ordinary.iter().any(|operation| operation.id == copy.id) {
            return Err("duplicate terminal readback ID".into());
        }
        let mut final_copy = Readback::freeze(copy)?;
        let extent = TextureCopy::whole(screen.clone());
        if !same_copy(&final_copy.source, &extent) {
            return Err("terminal readback does not copy the full checked screen cell".into());
        }
        final_copy.source = extent;
        let path = TerminalPath::freeze(screen, ordinary)?;
        Ok(Self {
            ordinary: ordinary.iter().map(roster_entry).collect(),
            original_to_admitted: (0..ordinary.len()).collect(),
            diagnostics: BTreeMap::new(),
            final_copy,
            path,
        })
    }

    #[cfg(test)]
    pub(crate) fn register_readback(
        &mut self,
        index: usize,
        operation: &TypedOperation,
    ) -> Result<(), String> {
        if index > self.ordinary.len() + self.diagnostics.len() {
            return Err("diagnostic insertion is outside the ordinary prefix".into());
        }
        let readback = Readback::freeze(operation)?;
        self.diagnostics = std::mem::take(&mut self.diagnostics)
            .into_iter()
            .map(|(slot, work)| (slot + usize::from(slot >= index), work))
            .collect();
        self.diagnostics.insert(index, readback);
        for position in &mut self.original_to_admitted {
            *position += usize::from(*position >= index);
        }
        Ok(())
    }

    pub(super) fn verify(&self, compiled: &CompiledOperations) -> Result<(), ObservationError> {
        let (last, prefix) = compiled.operations().split_last().ok_or_else(|| {
            ObservationError::Terminal("admitted terminal readback is absent".into())
        })?;
        let positions = self.verify_map(prefix).map_err(ObservationError::Map)?;
        for (&index, diagnostic) in &self.diagnostics {
            diagnostic
                .verify(compiled, index, &prefix[index])
                .map_err(ObservationError::Map)?;
        }
        self.final_copy
            .verify(compiled, prefix.len(), last)
            .and_then(|()| self.path.verify(prefix, compiled, positions))
            .map_err(ObservationError::Terminal)
    }

    fn verify_map(&self, prefix: &[TypedOperation]) -> Result<&[usize], String> {
        if self.ordinary.len() + self.diagnostics.len() != prefix.len()
            || self.diagnostics.keys().any(|&index| index >= prefix.len())
        {
            return Err("ordinary and diagnostic roster does not cover the prefix".into());
        }
        let ordinary_slots =
            (0..prefix.len()).filter(|index| !self.diagnostics.contains_key(index));
        if !ordinary_slots.eq(self.original_to_admitted.iter().copied()) {
            return Err("original-to-admitted positions do not match the diagnostic gaps".into());
        }
        for (expected, &index) in self.ordinary.iter().zip(&self.original_to_admitted) {
            if roster_entry(&prefix[index]) != *expected {
                return Err(format!(
                    "operation {index}: ordinary ID or work kind changed"
                ));
            }
        }
        Ok(&self.original_to_admitted)
    }
}

fn roster_entry(operation: &TypedOperation) -> (RasterId, Discriminant<TypedWork>) {
    (operation.id, discriminant(&operation.work))
}

struct Readback {
    id: RasterId,
    source: TextureCopy,
    staging: BufferView,
    pitch: u32,
    rows: u32,
    row_bytes: u64,
}

impl Readback {
    fn freeze(operation: &TypedOperation) -> Result<Self, String> {
        let TypedWork::ReadbackTexture {
            source,
            destination,
            bytes_per_row,
            rows_per_image,
        } = &operation.work
        else {
            return Err("expected typed texture readback".into());
        };
        let format = source.view.view().texture().format();
        let blocks = format.block_dimensions();
        let bytes = format
            .block_copy_size(Some(source.view.range().aspect))
            .ok_or("unreadable texture aspect")?;
        let row_bytes = u64::from(source.extent[0].div_ceil(blocks.0)) * u64::from(bytes);
        if source.extent[1].div_ceil(blocks.1) != *rows_per_image
            || row_bytes.div_ceil(u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT))
                * u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
                != u64::from(*bytes_per_row)
            || !whole_staging(destination, *bytes_per_row, *rows_per_image)
        {
            return Err("noncanonical readback staging layout".into());
        }
        Ok(Self {
            id: operation.id,
            source: source.clone(),
            staging: destination.clone(),
            pitch: *bytes_per_row,
            rows: *rows_per_image,
            row_bytes,
        })
    }

    fn verify(
        &self,
        compiled: &CompiledOperations,
        index: usize,
        operation: &TypedOperation,
    ) -> Result<(), String> {
        let actual = Self::freeze(operation)?;
        if actual.id != self.id
            || !same_copy(&actual.source, &self.source)
            || !same_buffer(&actual.staging, &self.staging)
            || actual.staging.range() != self.staging.range()
            || (actual.pitch, actual.rows) != (self.pitch, self.rows)
        {
            return Err(format!(
                "operation {index}: readback source, layout or staging changed"
            ));
        }
        self.verify_accesses(compiled, index)?;
        if !compiled.has_exclusive_buffer_writer(self.id, &self.staging) {
            return Err(format!(
                "operation {index}: readback staging writer is not exclusive"
            ));
        }
        Ok(())
    }

    fn verify_accesses(&self, compiled: &CompiledOperations, index: usize) -> Result<(), String> {
        let Some(([read], writes)) = compiled.operation_accesses(index) else {
            return Err(format!(
                "operation {index}: missing indexed readback accesses"
            ));
        };
        if !same_cell(&read.view, &self.source.view)
            || (read.access, read.kind, read.before, read.store)
                != (
                    AccessMode::Read,
                    UseKind::Copy,
                    Some(self.source.view.version()),
                    true,
                )
        {
            return Err(format!(
                "operation {index}: readback has the wrong indexed source"
            ));
        }
        if writes.len() != self.rows as usize
            || !writes.iter().enumerate().all(|(row, write)| {
                let start = row as u64 * u64::from(self.pitch);
                same_buffer(&write.view, &self.staging)
                    && write.view.range() == (start..start + self.row_bytes)
                    && (write.access, write.kind, write.before)
                        == (AccessMode::Write, BufferUseKind::Copy, None)
            })
        {
            return Err(format!(
                "operation {index}: readback has the wrong indexed staging writes"
            ));
        }
        Ok(())
    }
}

fn same_copy(actual: &TextureCopy, expected: &TextureCopy) -> bool {
    same_cell(&actual.view, &expected.view)
        && (actual.origin, actual.extent, actual.before)
            == (expected.origin, expected.extent, expected.before)
}

fn same_cell(actual: &CheckedView, expected: &CheckedView) -> bool {
    actual.allocation() == expected.allocation()
        && actual.view().texture() == expected.view().texture()
        && actual.range() == expected.range()
        && actual.version() == expected.version()
        && actual.format().remove_srgb_suffix() == expected.format().remove_srgb_suffix()
}

fn same_buffer(actual: &BufferView, expected: &BufferView) -> bool {
    actual.allocation() == expected.allocation()
        && actual.buffer() == expected.buffer()
        && actual.version() == expected.version()
}

fn whole_staging(destination: &BufferView, pitch: u32, rows: u32) -> bool {
    let length = u64::from(pitch) * u64::from(rows);
    destination.range() == (0..length)
        && destination.buffer().size() == length
        && destination.version() == 1
        && destination.buffer().usage()
            == (wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST)
}
