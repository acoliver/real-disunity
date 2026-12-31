//! Format-neutral handoff and admission of offscreen work.
//!
//! A producer builds a [`PendingOffscreen`] packet. The consumer admits it on its own recording
//! and gets an [`AdmittedOffscreen`] to encode in that frame.

use std::sync::{Arc, Mutex};

#[cfg(feature = "unity")]
pub(crate) trait PendingProducer: Send + Sync {
    fn settle(self: Box<Self>, compiled: &CompiledOperations, verified_indices: &[usize]);
    fn settle_missing_operation_map(self: Box<Self>);
}

use worldrunner_render_gpu::submission::{FrameLease, Publications, SubmissionAuthority};
use worldrunner_render_post::contracts::{
    AllocationKey, CompiledOperations, ContractError, RasterId, ResourceRegistry, ResourceUse,
};
use worldrunner_render_post::{
    AuthoredEntry, FrameEntries, PassDeclaration, ProgramImports, ProgramSegment, ResourceRef,
    encode_program_segment,
};

use crate::budget::Reservation;
use crate::error::ProgramError;
use crate::resources::Pins;

pub(crate) mod mesh_hold;
#[cfg(feature = "unity")]
mod terminal;
#[cfg(feature = "unity")]
mod terminal_path;
#[cfg(feature = "unity")]
pub(crate) use terminal::TerminalCheck;

mod operation_list;
pub(crate) use operation_list::OperationList;
#[cfg(feature = "unity")]
pub(crate) use operation_list::OperationStorage;

/// A checked export and the precise texture it names in the frame plan.
pub(crate) struct Export {
    pub(crate) resource: ResourceRef,
    pub(crate) texture: wgpu::Texture,
}

/// The typed operations of one frame, awaiting admission on the frame that will run them.
pub struct PendingOffscreen {
    pub(crate) device: wgpu::Device,
    pub(crate) authority: SubmissionAuthority,
    pub(crate) lease: FrameLease,
    pub(crate) registry: ResourceRegistry,
    pub(crate) operations: OperationList,
    pub(crate) mesh_writes: Vec<(AllocationKey, mesh_hold::Hold)>,
    pub(crate) reads: Vec<ResourceUse>,
    pub(crate) exports: Vec<Export>,
    pub(crate) shares: Vec<Arc<Reservation>>,
    #[cfg(feature = "unity")]
    pub(crate) terminal: Option<Box<TerminalCheck>>,
    #[cfg(feature = "unity")]
    pub(crate) producer: Option<Box<dyn PendingProducer>>,
    #[cfg(feature = "test-support")]
    pub(crate) paired_identity: Option<paired_identity::IdentityToken>,
    #[cfg(feature = "test-support")]
    pub(crate) paired_identity_fault: bool,
    #[cfg(feature = "test-support")]
    pub(crate) original_roster: Option<paired_identity::OriginalOperationRoster>,
}

#[cfg(feature = "test-support")]
mod paired_identity;

#[cfg(feature = "test-support")]
pub(crate) use paired_identity::OriginalOperationRoster;
#[cfg(feature = "test-support")]
pub use paired_identity::{AdmittedRosterEntry, OperationRosterMismatch, PendingOffscreenIdentity};

/// Refusal of the observation carried by an otherwise valid packet.
#[derive(Debug, thiserror::Error)]
pub enum ObservationError {
    #[error("offscreen operation map: {0}")]
    Map(String),
    #[error("{0}")]
    Terminal(String),
}

#[derive(Debug, thiserror::Error)]
pub enum AdmissionError {
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error(transparent)]
    Program(#[from] ProgramError),
    #[error(transparent)]
    Observation(#[from] ObservationError),
}

impl PendingOffscreen {
    /// The authored operations in offer order, before admission.
    #[cfg(feature = "test-support")]
    pub fn operations_for_test(&self) -> &[worldrunner_render_post::contracts::TypedOperation] {
        self.operations.as_slice()
    }

    /// Whether the pending work exports `texture` itself as `resource`.
    #[must_use]
    pub fn exports_texture(&self, resource: ResourceRef, texture: &wgpu::Texture) -> bool {
        self.exports
            .iter()
            .any(|export| export.resource == resource && export.texture == *texture)
    }

    /// Whether no pending export names this resource, regardless of version or subresource.
    /// This test-support probe checks the packet before a caller withdraws another export.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn has_no_export_named(&self, name: &str) -> bool {
        self.exports
            .iter()
            .all(|export| export.resource.name != name)
    }

    /// Checks the operations and later reads, then retains the arena and storage on `encoder`'s
    /// frame until it completes. A failed contract check retains nothing on the frame.
    ///
    /// # Errors
    /// Fails for invalid operations or reads, a failed observation check, a retired arena, or
    /// an `encoder` that is not recording a frame of the producer's submission authority.
    pub fn admit(
        mut self,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<AdmittedOffscreen, AdmissionError> {
        #[cfg(feature = "unity")]
        let operation_storage = self.operations.storage();
        let compiled = self.registry.compile_operations_with_reads_and_census(
            &self.device,
            self.authority.census(),
            std::mem::take(&mut *self.operations),
            self.reads,
        )?;
        #[cfg(feature = "unity")]
        let ordinary_indices = self
            .terminal
            .map(|terminal| {
                terminal.verify(&compiled)?;
                Ok::<_, ObservationError>(terminal.original_to_admitted)
            })
            .transpose()?;
        #[cfg(not(feature = "unity"))]
        let ordinary_indices = None;
        #[cfg(feature = "unity")]
        let producer = self.producer;
        let admitted = AdmittedOffscreen {
            device: self.device,
            compiled,
            exports: self.exports,
            ordinary_indices,
            registry: self.registry,
            lease: self.lease,
            pins: Pins::new(&self.authority, self.shares),
            #[cfg(feature = "unity")]
            operation_storage,
            mesh_writes: Arc::new(Mutex::new(
                self.mesh_writes
                    .into_iter()
                    .map(|(key, hold)| (key, Arc::new(Mutex::new(Some(hold)))))
                    .collect(),
            )),
            mesh_write_transaction: Mutex::new(None),
            #[cfg(feature = "test-support")]
            paired_identity: self.paired_identity,
            #[cfg(feature = "test-support")]
            paired_identity_fault: self.paired_identity_fault,
            #[cfg(feature = "test-support")]
            original_roster: self.original_roster,
        };
        admitted.retain(encoder)?;
        #[cfg(feature = "unity")]
        if let Some(producer) = producer {
            if let Some(indices) = admitted.ordinary_indices.as_deref() {
                producer.settle(&admitted.compiled, indices);
            } else {
                producer.settle_missing_operation_map();
            }
        }
        Ok(admitted)
    }
}

/// Operations the contract accepted, held by a frame's retained arena. Only the code that
/// builds a frame's operations makes one.
pub struct AdmittedOffscreen {
    device: wgpu::Device,
    compiled: CompiledOperations,
    exports: Vec<Export>,
    ordinary_indices: Option<Vec<usize>>,
    registry: ResourceRegistry,
    lease: FrameLease,
    pins: Pins,
    #[cfg(feature = "unity")]
    operation_storage: Option<OperationStorage>,
    mesh_writes: Arc<Mutex<Vec<(AllocationKey, Arc<Mutex<Option<mesh_hold::Hold>>>)>>>,
    mesh_write_transaction: Mutex<Option<Publications>>,

    #[cfg(feature = "test-support")]
    paired_identity: Option<paired_identity::IdentityToken>,
    #[cfg(feature = "test-support")]
    paired_identity_fault: bool,
    #[cfg(feature = "test-support")]
    original_roster: Option<paired_identity::OriginalOperationRoster>,
}

impl std::fmt::Debug for AdmittedOffscreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdmittedOffscreen").finish_non_exhaustive()
    }
}

const fn assert_send_sync<T: Send + Sync>() {}
const _: () = assert_send_sync::<AdmittedOffscreen>();

#[cfg(feature = "unity")]
impl Drop for AdmittedOffscreen {
    fn drop(&mut self) {
        if let Some(storage) = &self.operation_storage {
            storage.recycle(self.compiled.take_reusable_operations());
        }
    }
}

impl AdmittedOffscreen {
    /// Whether this packet exports `texture` itself as `resource`.
    #[must_use]
    pub fn exports_texture(&self, resource: ResourceRef, texture: &wgpu::Texture) -> bool {
        self.exports
            .iter()
            .any(|export| export.resource == resource && export.texture == *texture)
    }

    /// The final admitted writer named by this exact resource and texture export.
    #[must_use]
    pub fn export_writer(
        &self,
        resource: ResourceRef,
        texture: &wgpu::Texture,
    ) -> Option<ExportWriter> {
        if !self
            .exports
            .iter()
            .any(|export| export.resource == resource && export.texture == *texture)
        {
            return None;
        }
        self.texture_writer(texture, resource.mip, resource.layer)
    }

    /// The final admitted writer of a texture cell, whether or not it has a named export.
    #[must_use]
    pub fn texture_writer(
        &self,
        texture: &wgpu::Texture,
        mip: u32,
        layer: u32,
    ) -> Option<ExportWriter> {
        let (operation_index, operation, view) =
            self.compiled.last_texture_writer(texture, mip, layer)?;
        Some(ExportWriter {
            allocation: view.allocation(),
            operation_index,
            operation,
            version: view.version(),
        })
    }

    /// The admitted operations followed by `passes`, borrowing both lists for the frame executor.
    pub fn frame_entries<'a>(&'a self, passes: &'a [PassDeclaration]) -> FrameEntries<'a> {
        FrameEntries::ProgramThenFeatures {
            packet: &self.compiled,
            registry: &self.registry,
            passes,
        }
    }

    /// Ordered authored contributions. The original `RasterId` remains in each payload for
    /// producer diagnostics; its execution identity is the authored entry's occurrence.
    pub fn entries(&self) -> impl Iterator<Item = AuthoredEntry<'_>> {
        self.frame_entries(&[]).ordered()
    }

    pub fn imports(&self) -> ProgramImports<'_> {
        ProgramImports::from_packet(&self.registry, &self.compiled)
    }

    /// The identity of each operation in producer order.
    pub fn ids(&self) -> impl Iterator<Item = RasterId> + '_ {
        self.compiled.ids()
    }

    /// The producer's verified ordinary-to-compiled positions on an observed packet.
    /// Ordinary packets carry no observation map.
    #[must_use]
    pub fn ordinary_operation_indices(&self) -> Option<&[usize]> {
        self.ordinary_indices.as_deref()
    }

    #[cfg(all(test, feature = "unity"))]
    pub(crate) fn compiled(&self) -> &CompiledOperations {
        &self.compiled
    }

    /// Makes the frame `encoder` records retain the arena and the storage of the operations.
    /// Admission does this once; a consumer that encodes into a later frame does it again.
    ///
    /// # Errors
    /// Fails with `Expired` when the arena has retired, with `ForeignAuthority` for a frame of
    /// another authority and when `encoder` is not a frame being recorded.
    pub fn retain(&self, encoder: &wgpu::CommandEncoder) -> Result<(), ProgramError> {
        self.lease.check()?;
        Publications::retain_lease(encoder, &self.lease)?;
        self.pins.retain(encoder)
    }

    /// Publishes this packet's mesh writes only if the recording frame is submitted.
    pub fn stage_mesh_writes(
        &self,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let mut staged = self
            .mesh_write_transaction
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let publications = Publications::for_encoder(encoder)
            .map_err(worldrunner_render_post::FrameError::from)?;
        if staged.as_ref().is_some_and(|previous| {
            previous.status() != worldrunner_render_gpu::submission::TransactionStatus::Cancelled
        }) {
            return Err(worldrunner_render_post::FrameError::FeaturePreparation {
                feature: "offscreen mesh upload",
                reason: "mesh writes were already staged from this packet".into(),
            });
        }
        let writes = self
            .mesh_writes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if writes.iter().all(|(_, hold)| {
            hold.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_none()
        }) {
            return Ok(());
        }
        for (key, hold) in writes.iter() {
            let hold = Arc::clone(hold);
            publications
                .stage_write(
                    worldrunner_render_gpu::submission::capture::WriteKey::Resource {
                        id: key.id(),
                        generation: key.generation(),
                    },
                    move || {
                        if let Some(hold) = hold
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .take()
                        {
                            hold.submit();
                        }
                    },
                )
                .map_err(ContractError::CaptureWrite)?;
        }
        *staged = Some(publications);
        Ok(())
    }

    /// Records this admitted packet through the shared authored-entry compiler and loop.
    pub fn encode_authored(
        &self,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let entries: Vec<_> = self.entries().collect();
        let segment = ProgramSegment::new(&entries, self.imports())?;
        self.stage_mesh_writes(encoder)?;
        encode_program_segment(&self.device, encoder, segment)
    }

    /// Records and finishes this packet on its active recording, discarding it on any GPU
    /// validation error before the caller can enqueue it.
    pub fn prepare_authored(
        &self,
        mut frame: worldrunner_render_gpu::submission::RecordingFrame,
    ) -> Result<worldrunner_render_gpu::submission::PreparedFrame, ProgramError> {
        crate::runtime::guarded(&self.device, || {
            self.encode_authored(&mut frame)?;
            Ok(frame.finish())
        })?
    }
}

/// Identity and checked version of the final admitted writer of one texture cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportWriter {
    allocation: AllocationKey,
    operation_index: usize,
    operation: RasterId,
    version: u32,
}

impl ExportWriter {
    pub const fn allocation(self) -> AllocationKey {
        self.allocation
    }

    pub const fn operation_index(self) -> usize {
        self.operation_index
    }

    pub const fn operation(self) -> RasterId {
        self.operation
    }

    pub const fn version(self) -> u32 {
        self.version
    }
}
