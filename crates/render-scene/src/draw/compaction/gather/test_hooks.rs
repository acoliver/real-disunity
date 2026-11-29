//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Scratch {
    /// Bytes of the run list buffer, zero before the first gather.
    pub fn bytes(&self) -> u64 {
        self.runs.as_deref().map_or(0, Buffer::size)
    }

    /// Where the run list bytes live and how much they can hold.
    pub fn bytes_buffer(&self) -> (usize, usize) {
        (self.bytes.as_ptr() as usize, self.bytes.capacity())
    }
}

/// The run list of [`write_run_bytes`] in a new buffer.
pub(crate) fn run_bytes(runs: &[Run]) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_run_bytes(runs, &mut bytes);
    bytes
}
