use worldrunner_render_post::contracts::RasterId;

use super::{
    AuthoredProducer, Backing, CheckedProducer, ColorCell, FirstEvent, FirstEventKind,
    ResolvedProducer,
};
pub use worldrunner_render_post::contracts::{AccessMode, TextureRange};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeIdentity(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedCopyFact {
    pub native_identity: NativeIdentity,
    pub backing: Backing,
    pub range: TextureRange,
    pub version: u32,
    pub sample_count: u32,
    pub origin: wgpu::Origin3d,
    pub extent: wgpu::Extent3d,
    pub whole_extent: wgpu::Extent3d,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeWriteFact {
    pub native_identity: NativeIdentity,
    pub backing: Backing,
    pub range: TextureRange,
    pub access: AccessMode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaterOperationFact {
    pub id: RasterId,
    pub native_writes: Vec<NativeWriteFact>,
    pub copy_source: Option<CheckedCopyFact>,
}

/// A value-only candidate. It neither admits a packet nor settles an observation.
pub struct ProducerCandidate {
    selected: AuthoredProducer,
    pub(super) producer: ResolvedProducer,
    native_identity: NativeIdentity,
    admitted_index: usize,
}

/// Resolves supplied writer facts and translates the original index through the supplied roster.
///
/// # Errors
/// Returns the producer resolution or index mapping refusal.
pub fn resolve_selected_candidate(
    selected: &AuthoredProducer,
    backing: Backing,
    native_identity: NativeIdentity,
    operations: &[super::OperationFact],
    original_start: usize,
    map: &[usize],
) -> Result<ProducerCandidate, super::ProducerRefusal> {
    let end = original_start
        .checked_add(operations.len())
        .ok_or(super::ProducerRefusal::InvalidOperationRange)?;
    if end > map.len() {
        return Err(super::ProducerRefusal::MissingOperationMap);
    }
    let mut producer = super::resolve_authored_producer(selected, backing, operations)
        .map_err(super::ProducerRefusal::Resolve)?;
    let original = original_start
        .checked_add(producer.operation_index)
        .ok_or(super::ProducerRefusal::InvalidOperationRange)?;
    let admitted_index = *map
        .get(original)
        .ok_or(super::ProducerRefusal::MissingOperationMap)?;
    producer.operation_index = original;
    Ok(ProducerCandidate {
        selected: *selected,
        producer,
        native_identity,
        admitted_index,
    })
}

impl ProducerCandidate {
    /// Walks later operation facts in original order and reports the first relevant event.
    ///
    /// # Errors
    /// Returns a mapping or operation projection refusal.
    pub fn finish(
        self,
        sample_count: u32,
        mut operation_at: impl FnMut(usize, usize) -> Result<LaterOperationFact, super::ProducerRefusal>,
        map: &[usize],
    ) -> Result<CheckedProducer, super::ProducerRefusal> {
        if self.admitted_index
            != *map
                .get(self.producer.operation_index)
                .ok_or(super::ProducerRefusal::MissingOperationMap)?
        {
            return Err(super::ProducerRefusal::MissingOperationMap);
        }
        let selected_range = TextureRange::single(
            self.producer.cell.mip,
            self.producer.cell.layer,
            self.producer.cell.aspect,
        );
        let mut first_event = None;
        for original in self.producer.operation_index + 1..map.len() {
            let admitted = *map
                .get(original)
                .ok_or(super::ProducerRefusal::MissingOperationMap)?;
            let operation = operation_at(original, admitted)?;
            if operation.native_writes.iter().any(|write| {
                write.access != AccessMode::Read
                    && write.native_identity == self.native_identity
                    && write.range.overlaps(&selected_range)
            }) {
                first_event = Some(FirstEvent {
                    operation_index: original,
                    admitted_index: admitted,
                    id: operation.id,
                    kind: FirstEventKind::Overwrite,
                });
                break;
            }
            if operation
                .copy_source
                .as_ref()
                .is_some_and(|copy| exact_copy(copy, self.producer.cell, self.native_identity))
            {
                first_event = Some(FirstEvent {
                    operation_index: original,
                    admitted_index: admitted,
                    id: operation.id,
                    kind: FirstEventKind::CopySource,
                });
                break;
            }
        }
        Ok(CheckedProducer {
            producer: self.producer,
            admitted_index: self.admitted_index,
            authored_ordinal: self.selected.work_ordinal,
            record_index: self.selected.record_index,
            slot: self.selected.output.slot,
            sample_count,
            first_event,
        })
    }
}

fn exact_copy(copy: &CheckedCopyFact, selected: ColorCell, native: NativeIdentity) -> bool {
    copy.native_identity == native
        && copy.backing == selected.backing
        && copy.range == TextureRange::single(selected.mip, selected.layer, selected.aspect)
        && copy.version == selected.version
        && copy.sample_count == 1
        && copy.origin == wgpu::Origin3d::ZERO
        && copy.extent == copy.whole_extent
}
