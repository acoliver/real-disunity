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
    let copy_source = match &operation.work {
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
    };
    Ok(LaterOperationFact {
        id: operation.id,
        native_writes,
        copy_source,
    })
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
        TypedWork::Draws { pass, draws } => {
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
mod selected_candidate_value_tests {
    use super::{
        AccessMode, AuthoredProducer, Backing, CheckedCopyFact, ColorCell, ColorOutput,
        ColorSlotFact, FirstEventKind, LaterOperationFact, NativeIdentity, NativeWriteFact,
        OperationFact, OperationWork, ProducerRefusal, RasterId, StageId,
        resolve_selected_candidate,
    };
    use crate::ids::TextureId;
    use worldrunner_render_post::contracts::TextureRange;

    const SELECTED_BACKING: Backing = Backing {
        allocation_id: 9,
        generation: 4,
    };
    const NATIVE_IDENTITY: NativeIdentity = NativeIdentity(0xabc);
    const ORIGINAL_START: usize = 12;
    const SELECTED_ORIGINAL: usize = 12;
    const SELECTED_ADMITTED: usize = 15;

    fn selected() -> AuthoredProducer {
        AuthoredProducer {
            work_ordinal: 71,
            record_index: 8,
            output: ColorOutput {
                slot: 2,
                texture: TextureId(17),
                mip: 2,
            },
        }
    }

    fn id(name: &'static str, occurrence: u32) -> RasterId {
        RasterId::new(StageId::new(name, 0), occurrence)
    }

    fn source_cell(version: u32) -> ColorCell {
        ColorCell {
            texture: TextureId(17),
            backing: SELECTED_BACKING,
            mip: 2,
            layer: 0,
            aspect: wgpu::TextureAspect::All,
            version,
        }
    }

    fn operations() -> Vec<OperationFact> {
        vec![OperationFact {
            id: id("selected writer", 31),
            source_record: Some(8),
            work: OperationWork::Draws {
                draw_count: 1,
                colors: vec![
                    None,
                    None,
                    Some(ColorSlotFact {
                        cell: source_cell(1),
                        store: wgpu::StoreOp::Store,
                        clears: false,
                        draw_writes: true,
                        resolve: None,
                    }),
                ],
            },
        }]
    }

    fn admitted_indices() -> Vec<usize> {
        (0..12).chain([15, 17, 20]).collect()
    }

    fn extent(width: u32, height: u32) -> wgpu::Extent3d {
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        }
    }

    fn checked_copy() -> CheckedCopyFact {
        CheckedCopyFact {
            native_identity: NATIVE_IDENTITY,
            backing: SELECTED_BACKING,
            range: TextureRange {
                mips: 2..3,
                layers: 0..1,
                aspect: wgpu::TextureAspect::All,
            },
            version: 1,
            sample_count: 1,
            origin: wgpu::Origin3d::ZERO,
            extent: extent(8, 8),
            whole_extent: extent(8, 8),
        }
    }

    fn later(id: RasterId) -> LaterOperationFact {
        LaterOperationFact {
            id,
            copy_source: None,
            native_writes: Vec::new(),
        }
    }

    fn candidate() -> super::ProducerCandidate {
        resolve_selected_candidate(
            &selected(),
            SELECTED_BACKING,
            NATIVE_IDENTITY,
            &operations(),
            ORIGINAL_START,
            &admitted_indices(),
        )
        .expect("selected authored writer resolves from value facts")
    }

    #[test]
    fn selected_candidate_finishes_with_first_exact_copy_before_later_write() {
        let admitted = admitted_indices();
        let mut calls = 0;
        let result = candidate()
            .finish(
                1,
                |original, compiled| {
                    calls += 1;
                    match calls {
                        1 => {
                            assert_eq!(original, SELECTED_ORIGINAL + 1);
                            assert_eq!(compiled, 17);
                            let mut first_copy = later(id("copy selected", 42));
                            first_copy.copy_source = Some(checked_copy());
                            Ok(first_copy)
                        }
                        2 => {
                            assert_eq!(original, SELECTED_ORIGINAL + 2);
                            assert_eq!(compiled, 20);
                            let mut overwrite = later(id("later overwrite", 43));
                            overwrite.native_writes.push(NativeWriteFact {
                                native_identity: NATIVE_IDENTITY,
                                backing: SELECTED_BACKING,
                                range: TextureRange {
                                    mips: 2..3,
                                    layers: 0..1,
                                    aspect: wgpu::TextureAspect::All,
                                },
                                access: AccessMode::Write,
                            });
                            Ok(overwrite)
                        }
                        _ => unreachable!("end of the verified roster"),
                    }
                },
                &admitted,
            )
            .expect("valid selected candidate and first later consumer");
        assert_eq!(
            calls, 1,
            "the later overwrite must not replace the first copy"
        );

        assert_eq!(result.authored_ordinal, 71);
        assert_eq!(result.record_index, 8);
        assert_eq!(result.producer.operation_index, SELECTED_ORIGINAL);
        assert_eq!(result.producer.id, id("selected writer", 31));
        assert_eq!(result.producer.cell, source_cell(1));
        assert_eq!(result.admitted_index, SELECTED_ADMITTED);
        assert_eq!(result.sample_count, 1);
        assert_eq!(
            result.first_event,
            Some(super::FirstEvent {
                operation_index: SELECTED_ORIGINAL + 1,
                admitted_index: 17,
                id: id("copy selected", 42),
                kind: FirstEventKind::CopySource,
            })
        );
    }

    #[test]
    fn exact_cell_copy_rejects_partial_ranges_origins_versions_and_multisampling() {
        let admitted = admitted_indices();
        for mutate in [
            0, // non-singleton mip range
            1, // non-singleton layer range
            2, // nonzero copy origin
            3, // wrong version
            4, // multisampled source
            5, // extent is a partial region
        ] {
            let result = candidate()
                .finish(
                    1,
                    move |_, _| {
                        let mut source = checked_copy();
                        match mutate {
                            0 => source.range.mips = 2..4,
                            1 => source.range.layers = 0..3,
                            2 => source.origin.x = 1,
                            3 => source.version = 2,
                            4 => source.sample_count = 4,
                            5 => source.extent = extent(4, 8),
                            _ => unreachable!(),
                        }
                        let mut copy = later(id("partial or mismatched copy", 43));
                        copy.copy_source = Some(source);
                        Ok(copy)
                    },
                    &admitted,
                )
                .expect("unmatched copy is not a first consumer");
            assert_eq!(result.first_event, None, "case {mutate}");
        }
    }

    #[test]
    fn overlapping_native_alias_write_precedes_copy_even_with_a_different_backing_key() {
        let admitted = admitted_indices();
        let result = candidate()
            .finish(
                1,
                |_, _| {
                    let mut operation = later(id("alias write then copy", 44));
                    operation.native_writes.push(NativeWriteFact {
                        native_identity: NATIVE_IDENTITY,
                        backing: Backing {
                            allocation_id: 900,
                            generation: 12,
                        },
                        range: TextureRange {
                            mips: 2..3,
                            layers: 0..1,
                            aspect: wgpu::TextureAspect::All,
                        },
                        access: AccessMode::Write,
                    });
                    operation.copy_source = Some(checked_copy());
                    Ok(operation)
                },
                &admitted,
            )
            .expect("native identity and overlap establish the overwrite");
        assert_eq!(
            result.first_event,
            Some(super::FirstEvent {
                operation_index: SELECTED_ORIGINAL + 1,
                admitted_index: 17,
                id: id("alias write then copy", 44),
                kind: FirstEventKind::Overwrite,
            })
        );
    }

    #[test]
    fn nonoverlapping_or_different_native_identity_writes_do_not_claim_overwrite() {
        let admitted = admitted_indices();
        for (native_identity, range) in [
            (
                NATIVE_IDENTITY,
                TextureRange {
                    mips: 3..4,
                    layers: 0..1,
                    aspect: wgpu::TextureAspect::All,
                },
            ),
            (
                NativeIdentity(0xabd),
                TextureRange {
                    mips: 2..3,
                    layers: 0..1,
                    aspect: wgpu::TextureAspect::All,
                },
            ),
        ] {
            let result = candidate()
                .finish(
                    1,
                    move |_, _| {
                        let mut operation = later(id("irrelevant write", 45));
                        operation.native_writes.push(NativeWriteFact {
                            native_identity,
                            backing: SELECTED_BACKING,
                            range: range.clone(),
                            access: AccessMode::Write,
                        });
                        Ok(operation)
                    },
                    &admitted,
                )
                .expect("unrelated write is ignored");
            assert_eq!(result.first_event, None);
        }
    }

    #[test]
    fn candidate_rejects_unmapped_selected_positions() {
        let mut unmapped = admitted_indices();
        unmapped.truncate(SELECTED_ORIGINAL);
        assert!(matches!(
            resolve_selected_candidate(
                &selected(),
                SELECTED_BACKING,
                NATIVE_IDENTITY,
                &operations(),
                ORIGINAL_START,
                &unmapped,
            ),
            Err(ProducerRefusal::MissingOperationMap)
        ));
    }
}

#[cfg(test)]
mod refusal_ordering_followup_tests;
