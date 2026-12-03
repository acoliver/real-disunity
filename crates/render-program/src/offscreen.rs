//! Format-neutral handoff and admission of offscreen work.
//!
//! A producer builds a [`PendingOffscreen`] packet. The consumer admits it on its own recording
//! and gets an [`AdmittedOffscreen`] to encode in that frame.

use std::sync::Arc;

#[cfg(feature = "unity")]
pub(crate) trait PendingProducer: Send + Sync {
    fn settle(self: Box<Self>, compiled: &CompiledOperations, verified_indices: &[usize]);
    fn settle_missing_operation_map(self: Box<Self>);
}

use worldrunner_render_gpu::submission::{FrameLease, Publications, SubmissionAuthority};
use worldrunner_render_post::contracts::{
    CompiledOperations, ContractError, RasterId, ResourceRegistry, ResourceUse, TypedOperation,
};
use worldrunner_render_post::{
    FrameError, FrameOperations, OperationsOutput, ResourceRef, TimingState,
};

use crate::budget::Reservation;
use crate::error::ProgramError;
use crate::resources::Pins;

#[cfg(feature = "unity")]
mod terminal;
#[cfg(feature = "unity")]
mod terminal_path;
#[cfg(feature = "unity")]
pub(crate) use terminal::TerminalCheck;

/// A checked export and the precise texture it names in the frame plan.
pub(crate) struct Export {
    pub(crate) output: OperationsOutput,
    pub(crate) texture: wgpu::Texture,
}

/// The typed operations of one frame, awaiting admission on the frame that will run them.
pub struct PendingOffscreen {
    pub(crate) device: wgpu::Device,
    pub(crate) authority: SubmissionAuthority,
    pub(crate) lease: FrameLease,
    pub(crate) registry: ResourceRegistry,
    pub(crate) operations: Vec<TypedOperation>,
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
    /// Whether the pending work exports `texture` itself as `resource`.
    #[must_use]
    pub fn exports_texture(&self, resource: ResourceRef, texture: &wgpu::Texture) -> bool {
        self.exports
            .iter()
            .any(|export| export.output.resource == resource && export.texture == *texture)
    }

    /// Whether no pending export names this resource, regardless of version or subresource.
    /// This test-support probe checks the packet before a caller withdraws another export.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn has_no_export_named(&self, name: &str) -> bool {
        self.exports
            .iter()
            .all(|export| export.output.resource.name != name)
    }

    /// Drops the named export when the frame plan does not host it. The work still runs and
    /// writes its textures. Returns whether the export was present.
    pub fn withdraw_export(&mut self, resource: ResourceRef) -> bool {
        let before = self.exports.len();
        self.exports
            .retain(|export| export.output.resource != resource);
        self.exports.len() != before
    }

    /// Checks the operations and later reads, then retains the arena and storage on `encoder`'s
    /// frame until it completes. A failed contract check retains nothing on the frame.
    ///
    /// # Errors
    /// Fails for invalid operations or reads, a failed observation check, a retired arena, or
    /// an `encoder` that is not recording a frame of the producer's submission authority.
    pub fn admit(
        self,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<AdmittedOffscreen, AdmissionError> {
        let compiled = self.registry.compile_operations_with_reads(
            &self.device,
            &self.operations,
            &self.reads,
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
            compiled,
            ordinary_indices,
            registry: self.registry,
            lease: self.lease,
            pins: Pins::new(&self.authority, self.shares),
            exports: self
                .exports
                .into_iter()
                .map(|export| export.output)
                .collect(),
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
    compiled: CompiledOperations,
    ordinary_indices: Option<Vec<usize>>,
    registry: ResourceRegistry,
    lease: FrameLease,
    pins: Pins,
    exports: Vec<OperationsOutput>,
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

impl AdmittedOffscreen {
    /// The identity of each operation, in order, as the frame's timing names them.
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

    /// Encodes every operation, in order, into `encoder`. With the frame's `TimingState` each
    /// operation is a timed pass of the frame.
    ///
    /// # Errors
    /// Fails with the contract's error when a resource was replaced or the arena retired since
    /// admission.
    pub fn encode(
        &self,
        timing: Option<&TimingState>,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<(), ContractError> {
        match timing {
            Some(timing) => timing.encode_checked(&self.compiled, &self.registry, encoder),
            None => self.compiled.encode_checked(&self.registry, encoder, None),
        }
    }
}

/// A frame plan positions the admitted operations among its passes and the executor encodes them
/// there with the frame's timer.
///
/// The outputs are the textures the host exported before admission. Nothing else the operations
/// write is reported, so a frame that exports nothing leaves its operations unreadable to the
/// scene's passes.
impl FrameOperations for AdmittedOffscreen {
    fn produces(&self) -> &[OperationsOutput] {
        &self.exports
    }

    fn encode_operations(
        &self,
        timing: Option<&TimingState>,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<(), FrameError> {
        self.encode(timing, encoder).map_err(FrameError::from)
    }
}

#[cfg(test)]
mod auto_traits {
    fn send_and_sync<T: Send + Sync>() {}

    /// A frame's pending operations can move to the thread that admits them, with or without a
    /// pending producer.
    #[test]
    fn pending_offscreen_is_send_and_sync() {
        send_and_sync::<super::PendingOffscreen>();
    }
}
