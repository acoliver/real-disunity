//! Bytes of a resource the runtime's owner keeps itself, counted against the runtime's budget.

use crate::budget::{Note, Reservation};
use crate::error::ProgramError;
use crate::runtime::ProgramRuntime;
use worldrunner_render_gpu::configuration::AllocationSet;

/// `bytes` of a resource its owner holds outside the runtime, counted in
/// [`live_bytes`](ProgramRuntime::live_bytes) and against the runtime's budget until it drops.
pub struct ExternalHold {
    _reservation: Reservation,
}

impl std::fmt::Debug for ExternalHold {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExternalHold")
            .finish_non_exhaustive()
    }
}

impl ProgramRuntime {
    /// Counts `bytes` of a resource the owner creates and keeps itself, so one budget bounds what
    /// the owner holds and what the runtime allocates. The owner calls it before it creates the
    /// resource and keeps the hold as long as the resource lives.
    ///
    /// The bytes are counted as they are: the owner has checked its resource against the device,
    /// so no buffer rule (size limit, four-byte multiple) applies to them.
    ///
    /// # Errors
    /// Fails, with nothing counted, when the bytes would pass the budget, or are zero.
    pub fn hold_external(&self, label: &str, bytes: u64) -> Result<ExternalHold, ProgramError> {
        self.hold(bytes, Note::new(label, "external"))
    }

    /// [`hold_external`](Self::hold_external) for bytes the owner also counts in the authority's
    /// memory census, such as a buffer created through `census().create_buffer`. Admission
    /// takes the census's bytes that are not the runtime's own off the budget (see
    /// [`viewer_bytes`](Self::viewer_bytes)), and these are the runtime's own, so they come off
    /// once, not twice. Call it before the census counts the resource, as `hold_external` is.
    ///
    /// # Errors
    /// As [`hold_external`](Self::hold_external).
    pub fn hold_counted_external(
        &self,
        label: &str,
        bytes: u64,
    ) -> Result<ExternalHold, ProgramError> {
        self.hold(bytes, Note::new(label, "external").also_in_census())
    }

    fn hold(&self, bytes: u64, note: Note) -> Result<ExternalHold, ProgramError> {
        let mut allocations = AllocationSet::default();
        allocations.external("render-program external resource", bytes);
        let reservation = self.admit(&allocations, note)?;
        Ok(ExternalHold {
            _reservation: reservation,
        })
    }
}
