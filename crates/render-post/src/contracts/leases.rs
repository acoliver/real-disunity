use super::{CheckedView, ContractError, operations::StagedUpload};
use worldrunner_render_gpu::submission::{FrameOwner, Publications, SubmitError};

fn retention_error(error: &SubmitError) -> ContractError {
    match error {
        SubmitError::Lease(error) => ContractError::Lease(*error),
        SubmitError::Transaction(error) => ContractError::Transaction(*error),
        _ => unreachable!("lease retention does not submit work"),
    }
}

/// Keeps staged uploads counted until the frame of `encoder`, which copies from them, ends.
/// An encoder outside a frame has no completion to wait for, so its packet alone counts them.
pub(super) fn hold_staged<'a>(
    encoder: &wgpu::CommandEncoder,
    staged: impl Iterator<Item = &'a StagedUpload>,
) -> Result<(), ContractError> {
    let counted: Vec<_> = staged.map(|staged| staged.buffer.entry().clone()).collect();
    if counted.is_empty() || Publications::current().is_none() {
        return Ok(());
    }
    let publications = Publications::for_encoder(encoder).map_err(ContractError::Transaction)?;
    let owner = FrameOwner::new(counted, publications.authority());
    Publications::retain_lease(encoder, &owner.lease()).map_err(|error| retention_error(&error))?;
    owner.detach();
    Ok(())
}

impl CheckedView {
    pub(super) fn retain_lease(&self, encoder: &wgpu::CommandEncoder) -> Result<(), ContractError> {
        if let Some(lease) = &self.lease {
            lease.check().map_err(ContractError::Lease)?;
            Publications::retain_lease(encoder, lease).map_err(|error| retention_error(&error))?;
        }
        Ok(())
    }
}
