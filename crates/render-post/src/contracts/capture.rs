#[cfg(test)]
#[path = "label_tests.rs"]
mod label_tests;

use super::{
    AccessMode, AllocationKey, CompiledOperations, ContractError, ResourceRegistry, TypedOperation,
};
use worldrunner_render_gpu::submission::capture::{CaptureWrites, WriteKey};

/// Both segments are validated together, including cross-segment producer versions.
/// Splitting does not rename or reorder any operation's stage identity.
pub struct CompiledCapture {
    prefix: CompiledOperations,
    suffix: CompiledOperations,
    writes: CaptureWrites,
}
impl CompiledCapture {
    pub const fn prefix(&self) -> &CompiledOperations {
        &self.prefix
    }
    pub const fn suffix(&self) -> &CompiledOperations {
        &self.suffix
    }
    pub const fn writes(&self) -> &CaptureWrites {
        &self.writes
    }
}
impl ResourceRegistry {
    pub fn compile_capture(
        &self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        mut prefix: Vec<TypedOperation>,
        mut suffix: Vec<TypedOperation>,
        suffix_owned: &[AllocationKey],
    ) -> Result<CompiledCapture, ContractError> {
        let boundary = prefix.len();
        prefix.append(&mut suffix);
        let mut compiled = self.compile_operations_with_census(device, census, prefix)?;
        let suffix = CompiledOperations {
            operations: compiled.operations.split_off(boundary),
            labels: std::sync::OnceLock::new(),
            accesses: std::sync::Arc::new(
                std::sync::Arc::get_mut(&mut compiled.accesses)
                    .expect("newly compiled capture has no program entries")
                    .split_off(boundary),
            ),
            reads: Vec::new(),
            device: device.clone(),
            census: compiled.census.clone(),
            staging: std::sync::OnceLock::new(),
            run: std::sync::OnceLock::new(),
        };
        let writes = CaptureWrites::new(
            compiled.write_keys(),
            suffix.write_keys(),
            suffix_owned.iter().copied().map(write_key),
        )
        .map_err(ContractError::CaptureWrite)?;
        Ok(CompiledCapture {
            prefix: compiled,
            suffix,
            writes,
        })
    }
}
pub(super) fn write_key(key: AllocationKey) -> WriteKey {
    WriteKey::Resource {
        id: key.id(),
        generation: key.generation(),
    }
}
pub(super) fn validate_writes(
    encoder: &wgpu::CommandEncoder,
    keys: impl IntoIterator<Item = WriteKey>,
) -> Result<(), ContractError> {
    use worldrunner_render_gpu::submission::Publications;
    if Publications::current().is_some() {
        let publications =
            Publications::for_encoder(encoder).map_err(ContractError::Transaction)?;
        for key in keys {
            publications
                .write(key)
                .map_err(ContractError::CaptureWrite)?;
        }
    }
    Ok(())
}
impl CompiledOperations {
    pub(super) fn write_keys(&self) -> Vec<WriteKey> {
        self.operations
            .iter()
            .zip(self.accesses.iter())
            .flat_map(|(operation, accesses)| {
                accesses
                    .textures(operation)
                    .filter(|usage| usage.access != AccessMode::Read)
                    .map(|usage| write_key(usage.view.allocation()))
                    .chain(
                        accesses
                            .buffers(operation)
                            .iter()
                            .filter(|usage| usage.access != AccessMode::Read)
                            .map(|usage| write_key(usage.view.allocation())),
                    )
            })
            .collect()
    }
}
