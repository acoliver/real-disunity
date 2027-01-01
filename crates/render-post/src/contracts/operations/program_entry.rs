#[cfg(feature = "test-support")]
use super::native_trace;
use super::{Accesses, ContractError, OperationEncoding, TypedOperation};
use crate::contracts::{AccessMode, capture, validation::TextureAccess};
use worldrunner_render_gpu::census::MemoryCensus;

pub(in crate::contracts) enum ProgramAccesses {
    Packet(usize),
    Local(Accesses),
}

impl ProgramAccesses {
    fn row<'a>(&'a self, rows: Option<&'a [Accesses]>) -> Option<&'a Accesses> {
        match self {
            Self::Packet(index) => rows.and_then(|rows| rows.get(*index)),
            Self::Local(row) => Some(row),
        }
    }
}

pub(in crate::contracts) struct ProgramEntry {
    device: wgpu::Device,
    staging: Option<super::StagedUpload>,
    accesses: ProgramAccesses,
}

impl ProgramEntry {
    #[cfg(test)]
    pub(in crate::contracts) fn upload_staging(&self) -> Option<&wgpu::Buffer> {
        self.staging.as_ref().map(|staged| &*staged.buffer)
    }

    pub(in crate::contracts) fn staged(&self) -> Option<&super::StagedUpload> {
        self.staging.as_ref()
    }

    pub(in crate::contracts) fn new(
        device: &wgpu::Device,
        census: &MemoryCensus,
        operation: &TypedOperation,
        accesses: ProgramAccesses,
        staged: Option<&super::StagedUpload>,
    ) -> Result<Self, ContractError> {
        let staging = match staged {
            Some(staged) => Some(staged.clone()),
            None => super::stage_upload(device, census, operation)?,
        };
        Ok(Self {
            device: device.clone(),
            staging,
            accesses,
        })
    }

    pub(in crate::contracts) fn texture_reads<'a>(
        &'a self,
        operation: &'a TypedOperation,
        rows: Option<&'a [Accesses]>,
    ) -> Result<impl Iterator<Item = TextureAccess<'a>>, ContractError> {
        let accesses = self.accesses.row(rows).ok_or(ContractError::Pipeline)?;
        Ok(accesses
            .textures(operation)
            .filter(|usage| usage.access != AccessMode::Write))
    }

    pub(in crate::contracts) fn texture_writes<'a>(
        &'a self,
        operation: &'a TypedOperation,
        rows: Option<&'a [Accesses]>,
    ) -> Result<impl Iterator<Item = TextureAccess<'a>>, ContractError> {
        let accesses = self.accesses.row(rows).ok_or(ContractError::Pipeline)?;
        Ok(accesses
            .textures(operation)
            .filter(|usage| usage.access != AccessMode::Read))
    }

    pub(in crate::contracts) fn validate_writes(
        &self,
        operation: &TypedOperation,
        encoder: &wgpu::CommandEncoder,
        rows: Option<&[Accesses]>,
    ) -> Result<(), ContractError> {
        let Some(accesses) = self.accesses.row(rows) else {
            return Err(ContractError::Pipeline);
        };
        for usage in accesses.textures(operation) {
            usage.view.retain_lease(encoder)?;
        }
        let textures = accesses
            .textures(operation)
            .filter(|usage| usage.access != AccessMode::Read)
            .map(|usage| usage.view.allocation());
        let buffers = accesses
            .buffers(operation)
            .iter()
            .filter(|usage| usage.access != AccessMode::Read)
            .map(|usage| usage.view.allocation());
        capture::validate_writes(encoder, textures.chain(buffers).map(capture::write_key))
    }

    /// The accesses a trace of this entry records.
    #[cfg(feature = "test-support")]
    pub(in crate::contracts) fn traced_accesses<'a>(
        &'a self,
        rows: Option<&'a [Accesses]>,
    ) -> Result<&'a Accesses, ContractError> {
        self.accesses.row(rows).ok_or(ContractError::Pipeline)
    }

    pub(in crate::contracts) fn encode(
        &self,
        (operation, context): (&TypedOperation, &crate::DrawContext),
        encoder: &mut wgpu::CommandEncoder,
        stamp: Option<&crate::timing::Stamp>,
        #[cfg(feature = "test-support")] trace: Option<(
            &Accesses,
            &mut native_trace::ProgramTrace<'_>,
        )>,
    ) {
        let label = crate::PassId::Geometry(context.entry).encoder_label();
        #[cfg(feature = "test-support")]
        crate::entry_observation::record(crate::entry_observation::Recording::Entry(context.entry));
        #[cfg(feature = "test-support")]
        let emission = trace.as_ref().and_then(|(_, trace)| trace.before(encoder));
        let staging = self.staging.as_ref().map(|staged| &*staged.buffer);
        operation.encode(
            encoder,
            OperationEncoding {
                device: &self.device,
                staging,
                stamp,
                label: label.as_ref(),
                context: Some(context),
            },
            &mut |_, _| unreachable!("validated typed work"),
        );
        #[cfg(feature = "test-support")]
        if let Some((accesses, trace)) = trace {
            trace.after(
                operation,
                accesses.observed(operation),
                staging,
                emission,
                encoder,
            );
        }
    }
}
