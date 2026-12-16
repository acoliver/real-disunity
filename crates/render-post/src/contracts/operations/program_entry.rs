#[cfg(feature = "test-support")]
use super::native_trace;
use super::{Accesses, ContractError, OperationEncoding, TypedOperation, stage_upload};
use crate::contracts::{AccessMode, capture, validation::TextureAccess};

// The compiled schedule owns its entries. Share the packet's entire table so that
// retaining one row costs no extra allocation per operation.
pub(in crate::contracts) enum ProgramAccesses {
    Packet {
        rows: std::sync::Arc<Vec<Accesses>>,
        index: usize,
    },
    Local(Accesses),
}

impl ProgramAccesses {
    fn row(&self) -> &Accesses {
        match self {
            Self::Packet { rows, index } => &rows[*index],
            Self::Local(row) => row,
        }
    }
}

pub(in crate::contracts) struct ProgramEntry {
    staging: Option<wgpu::Buffer>,
    accesses: ProgramAccesses,
}

impl ProgramEntry {
    #[cfg(test)]
    pub(in crate::contracts) fn upload_staging(&self) -> Option<&wgpu::Buffer> {
        self.staging.as_ref()
    }

    pub(in crate::contracts) fn new(
        device: &wgpu::Device,
        operation: &TypedOperation,
        accesses: ProgramAccesses,
        staged: Option<&wgpu::Buffer>,
    ) -> Self {
        Self {
            staging: staged.cloned().or_else(|| stage_upload(device, operation)),
            accesses,
        }
    }

    pub(in crate::contracts) fn texture_reads<'a>(
        &'a self,
        operation: &'a TypedOperation,
    ) -> impl Iterator<Item = TextureAccess<'a>> {
        self.accesses
            .row()
            .textures(operation)
            .filter(|usage| usage.access != AccessMode::Write)
    }

    pub(in crate::contracts) fn texture_writes<'a>(
        &'a self,
        operation: &'a TypedOperation,
    ) -> impl Iterator<Item = TextureAccess<'a>> {
        self.accesses
            .row()
            .textures(operation)
            .filter(|usage| usage.access != AccessMode::Read)
    }

    pub(in crate::contracts) fn validate_writes(
        &self,
        operation: &TypedOperation,
        encoder: &wgpu::CommandEncoder,
    ) -> Result<(), ContractError> {
        for usage in self.accesses.row().textures(operation) {
            usage.view.retain_lease(encoder)?;
        }
        let textures = self
            .texture_writes(operation)
            .map(|usage| usage.view.allocation());
        let buffers = self
            .accesses
            .row()
            .buffers(operation)
            .iter()
            .filter(|usage| usage.access != AccessMode::Read)
            .map(|usage| usage.view.allocation());
        capture::validate_writes(encoder, textures.chain(buffers).map(capture::write_key))
    }

    pub(in crate::contracts) fn encode(
        &self,
        operation: &TypedOperation,
        context: &crate::DrawContext,
        encoder: &mut wgpu::CommandEncoder,
        stamp: Option<&crate::timing::Stamp>,
        #[cfg(feature = "test-support")] trace: Option<&mut native_trace::ProgramTrace<'_>>,
    ) {
        let label = crate::PassId::Geometry(context.entry).encoder_label();
        #[cfg(feature = "test-support")]
        crate::entry_observation::record(crate::entry_observation::Recording::Entry(context.entry));
        #[cfg(feature = "test-support")]
        let emission = trace.as_ref().and_then(|trace| trace.before(encoder));
        operation.encode(
            encoder,
            OperationEncoding {
                staging: self.staging.as_ref(),
                stamp,
                label: label.as_ref(),
                context: Some(context),
            },
            &mut |_, _| unreachable!("validated typed work"),
        );
        #[cfg(feature = "test-support")]
        if let Some(trace) = trace {
            trace.after(
                operation,
                self.accesses.row().observed(operation),
                self.staging.as_ref(),
                emission,
                encoder,
            );
        }
    }
}
