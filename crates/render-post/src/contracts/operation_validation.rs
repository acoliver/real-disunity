#[cfg(test)]
#[path = "operation_admit_memo_tests.rs"]
mod operation_admit_memo_tests;
#[cfg(test)]
#[path = "operation_cost_tests.rs"]
mod operation_cost_tests;
#[cfg(test)]
#[path = "operation_encode_cost_tests.rs"]
mod operation_encode_cost_tests;
#[cfg(test)]
#[path = "operation_lease_memo_tests.rs"]
mod operation_lease_memo_tests;
#[cfg(test)]
#[path = "operation_list_sharing_tests.rs"]
mod operation_list_sharing_tests;
#[cfg(test)]
#[path = "operation_shared_list_memo_tests.rs"]
mod operation_shared_list_memo_tests;
#[cfg(test)]
#[path = "pass_state_tests.rs"]
mod pass_state_tests;

use super::{
    AccessMode, BufferUse, BufferUseKind, CompiledOperations, ContractError, RasterPass,
    ResourceRegistry, ResourceUse, TypedOperation, TypedWork, UseKind,
};
use super::{
    buffers::BufferVersions,
    run_summary::RunSummary,
    validation::{TextureAccess, Versions},
};
use rustc_hash::{FxBuildHasher, FxHashSet};
#[cfg(test)]
use std::cell::Cell;
use std::sync::OnceLock;

#[cfg(test)]
thread_local! {
    static VERSION_WALKS: Cell<usize> = const { Cell::new(0) };
    static RUN_CHECKS: Cell<usize> = const { Cell::new(0) };
    static REFERENCE_WALK: Cell<bool> = const { Cell::new(false) };
}

/// Takes the number of per-operation version walks (`advance_versions`) made on this thread.
#[cfg(test)]
pub(super) fn take_version_walks() -> usize {
    VERSION_WALKS.replace(0)
}

/// Takes the number of summarised run version checks applied on this thread.
#[cfg(test)]
pub(super) fn take_run_checks() -> usize {
    RUN_CHECKS.replace(0)
}

/// Makes the stock compile advance one operation at a time, as the reference for the summary.
#[cfg(test)]
pub(super) fn set_reference_walk(on: bool) {
    REFERENCE_WALK.set(on);
}

// For short schedules the prefix scan costs less than allocating and hashing every ID.
const OPERATION_ID_HASH_THRESHOLD: usize = 192;

/// Declared accesses stay on the operation. Only transfers synthesize owned lists during
/// validation; raster observations materialize their contiguous slice on demand.
#[derive(Default)]
pub(super) struct Accesses {
    textures: Vec<ResourceUse>,
    buffers: Vec<BufferUse>,
    observed_raster: OnceLock<Vec<ResourceUse>>,
}

impl Accesses {
    pub(super) fn textures<'a>(
        &'a self,
        operation: &'a TypedOperation,
    ) -> impl Iterator<Item = TextureAccess<'a>> + Clone {
        operation
            .raster()
            .into_iter()
            .flat_map(RasterPass::accesses)
            .chain(
                self.non_raster_textures(operation)
                    .iter()
                    .map(TextureAccess::from),
            )
    }

    // Declared kinds are rejected on operations that synthesize transfer accesses.
    fn non_raster_textures<'a>(&'a self, operation: &'a TypedOperation) -> &'a [ResourceUse] {
        if self.textures.is_empty() {
            &operation.textures
        } else {
            &self.textures
        }
    }

    pub(super) fn buffers<'a>(&'a self, operation: &'a TypedOperation) -> &'a [BufferUse] {
        if self.buffers.is_empty() {
            &operation.buffers
        } else {
            &self.buffers
        }
    }

    pub(super) fn observed<'a>(
        &'a self,
        operation: &'a TypedOperation,
    ) -> (&'a [ResourceUse], &'a [BufferUse]) {
        let textures = match operation.raster() {
            Some(pass) => self
                .observed_raster
                .get_or_init(|| pass.accesses().map(TextureAccess::into_owned).collect()),
            None => self.non_raster_textures(operation),
        };
        (textures, self.buffers(operation))
    }
}
impl ResourceRegistry {
    /// Validates the entire list without allocating executable staging. The packet stages its
    /// uploads against a fresh census that counts nothing; callers that stage into a frame
    /// use [`Self::compile_operations_with_census`] with their authority's census.
    pub fn compile_operations(
        &self,
        device: &wgpu::Device,
        operations: Vec<TypedOperation>,
    ) -> Result<CompiledOperations, ContractError> {
        self.compile_operations_with_reads(device, operations, Vec::new())
    }

    /// Validates the list and stages its uploads against `census`, so the staging bytes count
    /// under the authority that owns the frame they are encoded into.
    pub fn compile_operations_with_census(
        &self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        operations: Vec<TypedOperation>,
    ) -> Result<CompiledOperations, ContractError> {
        self.compile_operations_with_reads_and_census(device, census, operations, Vec::new())
    }
    /// Validates the list and then `reads`: sampled reads in work the list does not contain,
    /// such as the draws of a stock pass that sample what the list rendered. Each read follows
    /// every operation, so it must name the version the list leaves, and the encode checks the
    /// views again with the list's own.
    pub fn compile_operations_with_reads(
        &self,
        device: &wgpu::Device,
        operations: Vec<TypedOperation>,
        reads: Vec<ResourceUse>,
    ) -> Result<CompiledOperations, ContractError> {
        self.compile_operations_with_reads_and_census(
            device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            operations,
            reads,
        )
    }

    /// [`Self::compile_operations_with_reads`], staging uploads against `census`.
    pub fn compile_operations_with_reads_and_census(
        &self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        operations: Vec<TypedOperation>,
        reads: Vec<ResourceUse>,
    ) -> Result<CompiledOperations, ContractError> {
        let mut textures = Versions::default();
        let mut buffers = BufferVersions::default();
        let mut operation_ids = (operations.len() > OPERATION_ID_HASH_THRESHOLD)
            .then(|| FxHashSet::with_capacity_and_hasher(operations.len(), FxBuildHasher));
        let mut accesses = Vec::with_capacity(operations.len());
        for (index, operation) in operations.iter().enumerate() {
            let duplicate = if let Some(operation_ids) = &mut operation_ids {
                !operation_ids.insert(operation.id)
            } else {
                operations[..index]
                    .iter()
                    .any(|other| other.id == operation.id)
            };
            if duplicate {
                return Err(ContractError::Raster(operation.id));
            }
            let usage = self
                .validate_operation(device, operation, &mut textures, &mut buffers)
                .map_err(|source| ContractError::Pass {
                    pass: operation.id,
                    source: Box::new(source),
                })?;
            accesses.push(usage);
        }
        self.validate_reads(&reads, &mut textures)?;
        Ok(CompiledOperations {
            operations,
            labels: OnceLock::new(),
            accesses: std::sync::Arc::new(accesses),
            reads,
            device: device.clone(),
            census: census.clone(),
            staging: OnceLock::new(),
            run: OnceLock::new(),
        })
    }
    pub(super) fn validate_reads(
        &self,
        reads: &[ResourceUse],
        textures: &mut Versions,
    ) -> Result<(), ContractError> {
        let reads = reads.iter().map(|usage| {
            if usage.access != AccessMode::Read || usage.kind != UseKind::Sampled {
                return Err(ContractError::Binding(usage.view.allocation));
            }
            Ok(TextureAccess::from(usage))
        });
        self.validate_texture_sequence(reads, |_| Ok(()), textures)
    }
    pub(super) fn validate_operation(
        &self,
        device: &wgpu::Device,
        operation: &TypedOperation,
        textures: &mut Versions,
        buffers: &mut BufferVersions,
    ) -> Result<Accesses, ContractError> {
        let recording =
            matches!(operation.work, TypedWork::Draws { .. }).then_some(&operation.recording);
        let admitted =
            recording.and_then(|recording| recording.matching_admission(device, operation));
        if let Some(admitted) = admitted {
            // Everything below that reads only the operation and the resources it names held
            // when it was last admitted. Version cells and uncovered binding leases are checked
            // again, while packet backing checks are tied to this admitted snapshot's revision.
            super::encode_stats::add(super::encode_stats::Count::OperationsReused, 1);
            let accesses = implicit_accesses(operation)?;
            if let Some(pass) = operation.raster() {
                super::validation::validate_resolves(self, device, pass)?;
            }
            self.advance_versions(operation, &accesses, textures, buffers)?;
            admitted.check_uncovered_leases(self)?;
            admitted.check_draws_fresh(self)?;
            return Ok(accesses);
        }
        validate_work(device, operation)?;
        let accesses = implicit_accesses(operation)?;
        self.validate_operation_accesses(device, operation, &accesses, textures, buffers)?;
        if let Some(recording) = recording {
            recording.admit(device, operation);
        }
        Ok(accesses)
    }

    /// Moves the version cells past every operation of `packet` in one step, checking the views,
    /// usages and starting versions of the run once. When any check refuses, or the run is not
    /// plainly admitted, the timeline is untouched and the caller advances one operation at a
    /// time, which reports the refusal.
    pub(super) fn advance_run(
        &self,
        packet: &CompiledOperations,
        textures: &mut Versions,
        buffers: &mut BufferVersions,
    ) -> bool {
        #[cfg(test)]
        if REFERENCE_WALK.get() {
            return false;
        }
        let summary = packet
            .run
            .get_or_init(|| RunSummary::build(&packet.operations, &packet.accesses));
        let applied = summary
            .as_ref()
            .is_some_and(|summary| summary.apply(self, textures, buffers).is_ok());
        #[cfg(test)]
        if applied {
            RUN_CHECKS.set(RUN_CHECKS.get() + 1);
        }
        applied
    }

    /// Moves the version cells past an operation that `compile_operations` already admitted.
    /// The views, usages and versions are still checked, so a read of a version the timeline no
    /// longer holds is refused; hazards, packet coverage and buffer overlap were settled at
    /// admission and are not walked again.
    pub(super) fn advance_versions(
        &self,
        operation: &TypedOperation,
        accesses: &Accesses,
        textures: &mut Versions,
        buffers: &mut BufferVersions,
    ) -> Result<(), ContractError> {
        #[cfg(test)]
        VERSION_WALKS.set(VERSION_WALKS.get() + 1);
        if let Some(pass) = operation.raster() {
            self.validate_texture_sequence(pass.accesses().map(Ok), |_| Ok(()), textures)?;
        } else {
            self.validate_texture_sequence(
                accesses
                    .non_raster_textures(operation)
                    .iter()
                    .map(|usage| Ok(TextureAccess::from(usage))),
                |_| Ok(()),
                textures,
            )?;
        }
        for usage in accesses.buffers(operation) {
            buffers.validate(self, usage)?;
        }
        Ok(())
    }

    pub(super) fn validate_operation_accesses(
        &self,
        device: &wgpu::Device,
        operation: &TypedOperation,
        accesses: &Accesses,
        textures: &mut Versions,
        buffers: &mut BufferVersions,
    ) -> Result<(), ContractError> {
        super::encode_stats::add(super::encode_stats::Count::OperationsValidated, 1);
        if let Some(pass) = operation.raster() {
            if pass.id != operation.id || !operation.textures.is_empty() {
                return Err(ContractError::Raster(operation.id));
            }
            self.validate_pass(device, pass, textures)?;
        } else {
            self.validate_accesses(device, accesses.non_raster_textures(operation), textures)?;
        }
        // Exclusivity comes first: a writable storage use overlapping a read of the same buffer is
        // a usage error before it is a byte hazard.
        super::buffer_scopes::validate(operation)?;
        let buffers_used = accesses.buffers(operation);
        validate_buffers(self, buffers_used, buffers)?;
        validate_packets(self, operation, buffers_used)?;
        if let TypedWork::Resolve {
            source,
            destination,
        } = &operation.work
        {
            let pass = RasterPass {
                id: operation.id,
                colors: Vec::new(),
                depth: None,
                uses: Vec::new().into(),
                bindings: Vec::new(),
            };
            super::validation::validate_resolve(self, device, source, destination, &pass)?;
        }
        Ok(())
    }
}
fn validate_packets(
    registry: &ResourceRegistry,
    operation: &TypedOperation,
    buffers: &[BufferUse],
) -> Result<(), ContractError> {
    // Implicit accesses use attachment/copy kinds and cannot cover a shader binding.
    let textures = operation
        .raster()
        .map_or(operation.textures.as_slice(), |pass| &pass.uses);
    for group in operation.bindings() {
        group.validate_uses(registry, textures)?;
        group.validate_buffers(registry, buffers)?;
    }
    if let TypedWork::Draws { pass, draws } = &operation.work {
        if !pass.bindings.is_empty() {
            return Err(ContractError::Pipeline);
        }
        super::encode_stats::add(super::encode_stats::Count::DrawsValidated, draws.len());
        for draw in draws.iter() {
            draw.validate(registry, pass, buffers)?;
        }
    }
    if let TypedWork::Fullscreen {
        vertices: Some(vertices),
        ..
    } = &operation.work
    {
        vertices.validate(registry, buffers)?;
    }
    Ok(())
}

fn validate_buffers(
    registry: &ResourceRegistry,
    accesses: &[BufferUse],
    versions: &mut BufferVersions,
) -> Result<(), ContractError> {
    for (index, usage) in accesses.iter().enumerate() {
        registry.check_buffer(&usage.view)?;
        for previous in &accesses[..index] {
            if previous.view.allocation == usage.view.allocation
                && super::buffers::overlaps(&previous.view.range, &usage.view.range)
                && (super::transfers::is_write(previous.access)
                    || super::transfers::is_write(usage.access))
            {
                return Err(ContractError::Hazard(usage.view.allocation));
            }
        }
    }
    for usage in accesses {
        versions.validate(registry, usage)?;
    }
    Ok(())
}
pub(super) fn implicit_accesses(operation: &TypedOperation) -> Result<Accesses, ContractError> {
    let mut textures = transfer_textures(operation)?;
    let mut buffers = buffer_accesses(operation)?;
    match &operation.work {
        TypedWork::CopyBufferToTexture {
            source,
            destination,
            bytes_per_row,
            rows_per_image,
        } => {
            let spans = super::transfers::texture_buffer(
                destination,
                source,
                *bytes_per_row,
                *rows_per_image,
                false,
            )?;
            textures.push(destination.usage(false)?);
            buffers.extend(
                spans
                    .into_iter()
                    .map(|span| BufferUse::read(span, BufferUseKind::Copy)),
            );
        }
        TypedWork::CopyTextureToBuffer {
            source,
            destination,
            bytes_per_row,
            rows_per_image,
        }
        | TypedWork::ReadbackTexture {
            source,
            destination,
            bytes_per_row,
            rows_per_image,
        } => {
            let spans = super::transfers::texture_buffer(
                source,
                destination,
                *bytes_per_row,
                *rows_per_image,
                true,
            )?;
            textures.push(source.usage(true)?);
            buffers.extend(
                spans
                    .into_iter()
                    .map(|span| BufferUse::write(span, BufferUseKind::Copy)),
            );
        }
        _ => {}
    }
    Ok(Accesses {
        textures,
        buffers,
        observed_raster: OnceLock::new(),
    })
}
fn transfer_textures(operation: &TypedOperation) -> Result<Vec<ResourceUse>, ContractError> {
    Ok(match &operation.work {
        TypedWork::CopyTexture {
            source,
            destination,
        } => {
            super::transfers::texture_copy(source, destination)?;
            vec![source.usage(true)?, destination.usage(false)?]
        }
        TypedWork::Resolve {
            source,
            destination,
        } => vec![
            ResourceUse::read(source.clone(), super::UseKind::Attachment),
            ResourceUse::write(destination.clone(), super::UseKind::Attachment),
        ],
        _ => Vec::new(),
    })
}
fn buffer_accesses(operation: &TypedOperation) -> Result<Vec<BufferUse>, ContractError> {
    let mut buffers = Vec::new();
    match &operation.work {
        TypedWork::CopyBuffer {
            source,
            destination,
        }
        | TypedWork::ReadbackBuffer {
            source,
            destination,
        } => {
            super::transfers::buffer_copy(source, destination)?;
            buffers.push(BufferUse::read(source.clone(), BufferUseKind::Copy));
            buffers.push(BufferUse::write(destination.clone(), BufferUseKind::Copy));
        }
        TypedWork::Upload { destination, bytes } => {
            validate_upload(destination, bytes)?;
            buffers.push(BufferUse::write(destination.clone(), BufferUseKind::Copy));
        }
        _ => {}
    }
    Ok(buffers)
}
pub(super) fn validate_work(
    device: &wgpu::Device,
    operation: &TypedOperation,
) -> Result<(), ContractError> {
    match &operation.work {
        TypedWork::Compute { workgroups, .. }
            if workgroups.iter().any(|&count| {
                count == 0 || count > device.limits().max_compute_workgroups_per_dimension
            }) =>
        {
            return Err(ContractError::Dispatch(*workgroups));
        }
        TypedWork::ReadbackBuffer { destination, .. }
        | TypedWork::ReadbackTexture { destination, .. }
            if !destination
                .buffer
                .usage()
                .contains(wgpu::BufferUsages::MAP_READ) =>
        {
            return Err(ContractError::Binding(destination.allocation));
        }
        _ => {}
    }
    validate_declared_kinds(operation)?;
    validate_dynamic_limits(device, operation)
}
fn validate_dynamic_limits(
    device: &wgpu::Device,
    operation: &TypedOperation,
) -> Result<(), ContractError> {
    if let TypedWork::Draws { draws, .. } = &operation.work {
        for draw in draws.iter() {
            super::layout_limits::validate(device, draw.bindings().iter())?;
        }
        return Ok(());
    }
    match &operation.work {
        TypedWork::Compute { bindings, .. } => {
            super::layout_limits::validate(device, bindings.iter().map(|(_, group)| group))
        }
        _ => super::layout_limits::validate(device, operation.raster_bindings().iter()),
    }
}

fn validate_upload(destination: &super::BufferView, bytes: &[u8]) -> Result<(), ContractError> {
    if !destination.range.start.is_multiple_of(4) || !bytes.len().is_multiple_of(4) {
        return Err(ContractError::CopyAlignment(destination.allocation));
    }
    if bytes.is_empty() || bytes.len() as u64 != destination.range.end - destination.range.start {
        return Err(ContractError::CopyExtent(destination.allocation));
    }
    Ok(())
}

fn validate_declared_kinds(operation: &TypedOperation) -> Result<(), ContractError> {
    let compute = matches!(operation.work, TypedWork::Compute { .. });
    if operation.raster().is_none()
        && let Some(usage) = operation.textures.iter().find(|usage| {
            !compute
                || !matches!(
                    usage.kind,
                    super::UseKind::Sampled | super::UseKind::Storage
                )
        })
    {
        return Err(ContractError::Binding(usage.view.allocation));
    }
    if let Some(usage) = operation.buffers.iter().find(|usage| {
        if operation.raster().is_some() {
            usage.kind == BufferUseKind::Copy
        } else {
            !compute || !matches!(usage.kind, BufferUseKind::Uniform | BufferUseKind::Storage)
        }
    }) {
        return Err(ContractError::Binding(usage.view.allocation));
    }
    Ok(())
}
