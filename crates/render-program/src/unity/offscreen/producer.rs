//! Authored Play color producers resolved against checked offscreen operations.

mod candidate;
pub use candidate::{
    AccessMode, CheckedCopyFact, LaterOperationFact, NativeIdentity, NativeWriteFact,
    ProducerCandidate, TextureRange, resolve_selected_candidate,
};

use std::ops::Range;
use std::sync::{Arc, OnceLock};

use worldrunner_render_post::AttachmentLoad;
pub use worldrunner_render_post::StageId;
pub use worldrunner_render_post::contracts::RasterId;
use worldrunner_render_post::contracts::{
    CheckedView, CompiledOperations, ResourceUse, TextureCopy, TypedOperation, TypedWork, UseKind,
};

use crate::ids::TextureId;

/// A logical color output requested by the Play adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorOutput {
    pub slot: usize,
    pub texture: TextureId,
    pub mip: u32,
}

/// The selected snapshot command and its position in the adapted record roster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthoredProducer {
    pub work_ordinal: usize,
    pub record_index: usize,
    pub output: ColorOutput,
}

/// Native allocation identity resolved independently of an operation's access row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backing {
    pub allocation_id: u64,
    pub generation: u32,
}

/// One exact texture cell at a checked build-local version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorCell {
    pub texture: TextureId,
    pub backing: Backing,
    pub mip: u32,
    pub layer: u32,
    pub aspect: wgpu::TextureAspect,
    pub version: u32,
}

/// Checked facts for one positional raster color attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorSlotFact {
    pub cell: ColorCell,
    pub store: wgpu::StoreOp,
    pub clears: bool,
    pub draw_writes: bool,
    pub resolve: Option<ColorCell>,
}

/// The work represented by a typed operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationWork {
    Other,
    Draws {
        draw_count: usize,
        colors: Vec<Option<ColorSlotFact>>,
    },
    Resolve {
        source: ColorCell,
        destination: ColorCell,
    },
}

/// A typed operation projected into producer-relevant facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperationFact {
    pub id: RasterId,
    pub source_record: Option<usize>,
    pub work: OperationWork,
}

/// A resolved output from the original typed operation roster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedProducer {
    pub operation_index: usize,
    pub id: RasterId,
    pub cell: ColorCell,
}

/// Why an authored producer could not be established from checked operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveProducerError {
    MissingSource,
    AmbiguousSource,
    WrongOutput,
    WrongBacking,
    Discarded,
    NoColorWrite,
    UnsupportedResolve,
}

/// The first checked operation that consumes or overwrites the selected cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirstEvent {
    pub operation_index: usize,
    pub admitted_index: usize,
    pub id: RasterId,
    pub kind: FirstEventKind,
}

/// Why an operation is the first event after the selected write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstEventKind {
    CopySource,
    Overwrite,
}

/// Checked producer evidence and its first later event, if one exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckedProducer {
    pub producer: ResolvedProducer,
    pub admitted_index: usize,
    pub authored_ordinal: usize,
    pub record_index: usize,
    pub slot: usize,
    pub sample_count: u32,
    pub first_event: Option<FirstEvent>,
}

/// Why checked admission could not establish producer evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProducerRefusal {
    MissingExpectedBacking,
    UnprovenSlots,
    MissingOperationMap,
    InvalidOperationRange,
    Resolve(ResolveProducerError),
    MissingCheckedAccess,
    InvalidNativeView,
}

/// Cloneable result channel settled only after checked admission retains its storage.
#[derive(Clone, Default)]
pub struct ProducerObservation(Arc<OnceLock<Result<CheckedProducer, ProducerRefusal>>>);

impl ProducerObservation {
    /// The settled checked result, or `None` before successful admission retention.
    #[must_use]
    pub fn result(&self) -> Option<Result<CheckedProducer, ProducerRefusal>> {
        self.0.get().copied()
    }

    fn settle(&self, result: Result<CheckedProducer, ProducerRefusal>) {
        let _ = self.0.set(result);
    }
}

/// A checked native backing and selected authored source waiting for admission.
pub struct ProducerPlan {
    selected: AuthoredProducer,
    original_indices: Range<usize>,
    expected: Option<(Backing, wgpu::Texture)>,
    slots_proven: bool,
    observation: ProducerObservation,
}

impl ProducerPlan {
    /// Carries the selected source and independently imported native backing into admission.
    #[must_use]
    pub fn new(
        selected: AuthoredProducer,
        original_indices: Range<usize>,
        expected: Option<(Backing, wgpu::Texture)>,
        slots_proven: bool,
        observation: ProducerObservation,
    ) -> Self {
        Self {
            selected,
            original_indices,
            expected,
            slots_proven,
            observation,
        }
    }

    /// Projects checked operations and settles the observation after admission retained storage.
    pub(crate) fn settle(self, compiled: &CompiledOperations, verified_indices: &[usize]) {
        let result = self.project(compiled, verified_indices);
        self.observation.settle(result);
    }

    pub(crate) fn settle_missing_operation_map(self) {
        self.observation
            .settle(Err(ProducerRefusal::MissingOperationMap));
    }

    fn project(
        &self,
        compiled: &CompiledOperations,
        verified_indices: &[usize],
    ) -> Result<CheckedProducer, ProducerRefusal> {
        if self.original_indices.start > self.original_indices.end
            || self.original_indices.end > verified_indices.len()
        {
            return Err(ProducerRefusal::InvalidOperationRange);
        }
        self.validate_selected_work(compiled, verified_indices)?;
        if !self.slots_proven {
            return Err(ProducerRefusal::UnprovenSlots);
        }
        let Some((expected_backing, expected_texture)) = &self.expected else {
            return Err(ProducerRefusal::MissingExpectedBacking);
        };
        let operations = self.project_roster(compiled, verified_indices, expected_texture)?;
        let candidate = resolve_selected_candidate(
            &self.selected,
            *expected_backing,
            NativeIdentity(1),
            &operations,
            self.original_indices.start,
            verified_indices,
        )?;
        let sample_count = self.verify_native_output(
            compiled,
            verified_indices,
            candidate.producer,
            expected_texture,
        )?;
        candidate.finish(
            sample_count,
            |_, admitted| {
                later_operation_fact(compiled, admitted, expected_texture, NativeIdentity(1))
            },
            verified_indices,
        )
    }

    fn validate_selected_work(
        &self,
        compiled: &CompiledOperations,
        verified_indices: &[usize],
    ) -> Result<(), ProducerRefusal> {
        match self.original_indices.len() {
            0 => {
                return Err(ProducerRefusal::Resolve(
                    ResolveProducerError::MissingSource,
                ));
            }
            1 => {}
            _ => {
                return Err(ProducerRefusal::Resolve(
                    ResolveProducerError::AmbiguousSource,
                ));
            }
        }
        let original = self.original_indices.start;
        let admitted = *verified_indices
            .get(original)
            .ok_or(ProducerRefusal::MissingOperationMap)?;
        let operation = compiled
            .operations()
            .get(admitted)
            .ok_or(ProducerRefusal::MissingOperationMap)?;
        let refusal = match &operation.work {
            TypedWork::Draws { pass, .. } => {
                if pass
                    .colors
                    .get(self.selected.output.slot)
                    .and_then(Option::as_ref)
                    .is_some_and(|color| color.resolve.is_some())
                {
                    ResolveProducerError::UnsupportedResolve
                } else {
                    return Ok(());
                }
            }
            TypedWork::Resolve { .. } => ResolveProducerError::UnsupportedResolve,
            _ => ResolveProducerError::NoColorWrite,
        };
        Err(ProducerRefusal::Resolve(refusal))
    }

    fn verify_native_output(
        &self,
        compiled: &CompiledOperations,
        verified_indices: &[usize],
        producer: ResolvedProducer,
        expected_texture: &wgpu::Texture,
    ) -> Result<u32, ProducerRefusal> {
        let admitted = *verified_indices
            .get(producer.operation_index)
            .ok_or(ProducerRefusal::MissingOperationMap)?;
        let operation = compiled
            .operations()
            .get(admitted)
            .ok_or(ProducerRefusal::MissingOperationMap)?;
        let TypedWork::Draws { pass, .. } = &operation.work else {
            return Err(ProducerRefusal::InvalidNativeView);
        };
        let color = pass
            .colors
            .get(self.selected.output.slot)
            .and_then(Option::as_ref)
            .ok_or(ProducerRefusal::InvalidNativeView)?;
        if color.view.view().texture() != expected_texture {
            return Err(ProducerRefusal::InvalidNativeView);
        }
        Ok(color.view.view().texture().sample_count())
    }

    fn project_roster(
        &self,
        compiled: &CompiledOperations,
        verified_indices: &[usize],
        expected_texture: &wgpu::Texture,
    ) -> Result<Vec<OperationFact>, ProducerRefusal> {
        let mut facts = Vec::with_capacity(self.original_indices.len());
        for original in self.original_indices.clone() {
            let admitted = *verified_indices
                .get(original)
                .ok_or(ProducerRefusal::MissingOperationMap)?;
            let operation = compiled
                .operations()
                .get(admitted)
                .ok_or(ProducerRefusal::MissingOperationMap)?;
            let (accesses, _) = compiled
                .operation_accesses(admitted)
                .ok_or(ProducerRefusal::MissingCheckedAccess)?;
            let origin = Some(self.selected.record_index);
            let fact = project_operation(operation, origin, accesses, |view| {
                if view.view().texture() == expected_texture {
                    self.selected.output.texture
                } else {
                    TextureId(u64::MAX)
                }
            });
            facts.push(fact);
        }
        Ok(facts)
    }
}

#[cfg(feature = "unity")]
impl crate::offscreen::PendingProducer for ProducerPlan {
    fn settle(self: Box<Self>, compiled: &CompiledOperations, verified_indices: &[usize]) {
        ProducerPlan::settle(*self, compiled, verified_indices);
    }

    fn settle_missing_operation_map(self: Box<Self>) {
        ProducerPlan::settle_missing_operation_map(*self);
    }
}

fn later_operation_fact(
    compiled: &CompiledOperations,
    admitted: usize,
    expected_texture: &wgpu::Texture,
    native_identity: NativeIdentity,
) -> Result<LaterOperationFact, ProducerRefusal> {
    let operation = compiled
        .operations()
        .get(admitted)
        .ok_or(ProducerRefusal::MissingOperationMap)?;
    let (accesses, _) = compiled
        .operation_accesses(admitted)
        .ok_or(ProducerRefusal::MissingCheckedAccess)?;
    let native = |view: &CheckedView| {
        if view.view().texture() == expected_texture {
            native_identity
        } else {
            NativeIdentity(0)
        }
    };
    let native_writes = accesses
        .iter()
        .filter(|usage| usage.access != AccessMode::Read)
        .map(|usage| NativeWriteFact {
            native_identity: native(&usage.view),
            backing: Backing {
                allocation_id: usage.view.allocation().id(),
                generation: usage.view.allocation().generation(),
            },
            range: usage.view.range().clone(),
            access: usage.access,
        })
        .collect();
    let copy_source = checked_copy_source(operation, accesses, expected_texture, native_identity);
    Ok(LaterOperationFact {
        id: operation.id,
        native_writes,
        copy_source,
    })
}

fn checked_copy_source(
    operation: &TypedOperation,
    accesses: &[ResourceUse],
    expected_texture: &wgpu::Texture,
    native_identity: NativeIdentity,
) -> Option<CheckedCopyFact> {
    let native = |view: &CheckedView| {
        if view.view().texture() == expected_texture {
            native_identity
        } else {
            NativeIdentity(0)
        }
    };
    match &operation.work {
        TypedWork::CopyTexture { source, .. } | TypedWork::CopyTextureToBuffer { source, .. } => {
            let source_view = &source.view;
            let mut matching = accesses.iter().filter(|usage| {
                usage.view.view().texture() == source_view.view().texture()
                    && usage.view.allocation() == source_view.allocation()
                    && usage.view.range() == source_view.range()
                    && usage.view.version() == source_view.version()
                    && usage.access == AccessMode::Read
                    && usage.kind == UseKind::Copy
                    && usage.before == Some(source_view.version())
            });
            let exact_row = matching.next().is_some() && matching.next().is_none();
            if exact_row {
                let whole = TextureCopy::whole(source_view.clone());
                let layers = &source_view.range().layers;
                let depth_or_array_layers = layers.end - layers.start;
                Some(CheckedCopyFact {
                    native_identity: native(source_view),
                    backing: Backing {
                        allocation_id: source_view.allocation().id(),
                        generation: source_view.allocation().generation(),
                    },
                    range: source_view.range().clone(),
                    version: source_view.version(),
                    sample_count: source_view.view().texture().sample_count(),
                    origin: wgpu::Origin3d {
                        x: source.origin[0],
                        y: source.origin[1],
                        z: 0,
                    },
                    extent: wgpu::Extent3d {
                        width: source.extent[0],
                        height: source.extent[1],
                        depth_or_array_layers,
                    },
                    whole_extent: wgpu::Extent3d {
                        width: whole.extent[0],
                        height: whole.extent[1],
                        depth_or_array_layers,
                    },
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Resolves one authored source by its preserved adapted-record origin.
///
/// # Errors
/// Returns the first failed identity, cell, backing, store or effective-write check.
pub fn resolve_authored_producer(
    selected: &AuthoredProducer,
    expected_backing: Backing,
    operations: &[OperationFact],
) -> Result<ResolvedProducer, ResolveProducerError> {
    let mut matching = operations
        .iter()
        .enumerate()
        .filter(|(_, operation)| operation.source_record == Some(selected.record_index));
    let (operation_index, operation) =
        matching.next().ok_or(ResolveProducerError::MissingSource)?;
    if matching.next().is_some() {
        return Err(ResolveProducerError::AmbiguousSource);
    }
    let (draw_count, colors) = match &operation.work {
        OperationWork::Draws { draw_count, colors } => (draw_count, colors),
        OperationWork::Resolve { .. } => return Err(ResolveProducerError::UnsupportedResolve),
        OperationWork::Other => return Err(ResolveProducerError::NoColorWrite),
    };
    let slot = colors
        .get(selected.output.slot)
        .and_then(Option::as_ref)
        .ok_or(ResolveProducerError::WrongOutput)?;
    if slot.resolve.is_some() {
        return Err(ResolveProducerError::UnsupportedResolve);
    }
    let cell = slot.cell;
    if cell.texture != selected.output.texture
        || cell.mip != selected.output.mip
        || cell.layer != 0
        || cell.aspect != wgpu::TextureAspect::All
    {
        return Err(ResolveProducerError::WrongOutput);
    }
    if cell.backing != expected_backing {
        return Err(ResolveProducerError::WrongBacking);
    }
    if slot.store != wgpu::StoreOp::Store {
        return Err(ResolveProducerError::Discarded);
    }
    if *draw_count == 0 || !slot.draw_writes {
        return Err(ResolveProducerError::NoColorWrite);
    }
    Ok(ResolvedProducer {
        operation_index,
        id: operation.id,
        cell,
    })
}

/// Projects one typed operation and its compiled checked access rows.
fn project_operation(
    operation: &TypedOperation,
    source_record: Option<usize>,
    accesses: &[ResourceUse],
    texture_for_view: impl Fn(&CheckedView) -> TextureId,
) -> OperationFact {
    let work = match &operation.work {
        TypedWork::Draws { pass, draws } => project_draws(pass, draws, accesses, &texture_for_view),
        TypedWork::Resolve {
            source,
            destination,
        } => OperationWork::Resolve {
            source: project_cell(source, texture_for_view(source)),
            destination: project_cell(destination, texture_for_view(destination)),
        },
        _ => OperationWork::Other,
    };
    OperationFact {
        id: operation.id,
        source_record,
        work,
    }
}

fn project_draws(
    pass: &worldrunner_render_post::contracts::RasterPass,
    draws: &[worldrunner_render_post::contracts::CheckedDraw],
    accesses: &[ResourceUse],
    texture_for_view: &impl Fn(&CheckedView) -> TextureId,
) -> OperationWork {
    let colors = pass
        .colors
        .iter()
        .enumerate()
        .map(|(slot, attachment)| {
            let attachment = attachment.as_ref()?;
            let view = &attachment.view;
            let usage = matching_attachment_access(accesses, view)?;
            let native = view.view().texture();
            if native.sample_count() != 1
                || !singleton(view)
                || view.range().aspect != wgpu::TextureAspect::All
            {
                return None;
            }
            let expected_access = if attachment.load == AttachmentLoad::Load {
                AccessMode::ReadWrite
            } else {
                AccessMode::Write
            };
            let before_valid = if expected_access == AccessMode::ReadWrite {
                attachment
                    .before
                    .is_some_and(|before| before < view.version())
            } else {
                attachment.before.is_none()
            };
            if !before_valid
                || usage.access != expected_access
                || usage.before != attachment.before
                || usage.store != (attachment.store == wgpu::StoreOp::Store)
            {
                return None;
            }
            Some(ColorSlotFact {
                cell: project_cell(view, texture_for_view(view)),
                store: attachment.store,
                clears: attachment.load != AttachmentLoad::Load,
                draw_writes: usage.access != AccessMode::Read
                    && draws.iter().any(|draw| draw.has_indexed_color_write(slot)),
                resolve: attachment
                    .resolve
                    .as_ref()
                    .map(|target| project_cell(target, texture_for_view(target))),
            })
        })
        .collect();
    OperationWork::Draws {
        draw_count: draws.len(),
        colors,
    }
}

fn matching_attachment_access<'a>(
    accesses: &'a [ResourceUse],
    view: &CheckedView,
) -> Option<&'a ResourceUse> {
    let mut matching = accesses.iter().filter(|usage| {
        usage.view.allocation() == view.allocation()
            && usage.view.range() == view.range()
            && usage.view.version() == view.version()
            && usage.view.view().texture() == view.view().texture()
            && usage.kind == UseKind::Attachment
    });
    let unique = matching.next()?;
    matching.next().is_none().then_some(unique)
}

fn singleton(view: &CheckedView) -> bool {
    view.range().mips.len() == 1 && view.range().layers.len() == 1
}

fn project_cell(view: &CheckedView, texture: TextureId) -> ColorCell {
    ColorCell {
        texture,
        backing: Backing {
            allocation_id: view.allocation().id(),
            generation: view.allocation().generation(),
        },
        mip: view.range().mips.start,
        layer: view.range().layers.start,
        aspect: view.range().aspect,
        version: view.version(),
    }
}

#[cfg(test)]
#[path = "producer/tests.rs"]
mod selected_candidate_value_tests;

#[cfg(test)]
mod refusal_ordering_followup_tests;
