//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl SceneGpu {
    /// Returns live mesh/material batch counts per pipeline variant.
    /// Visibility holes can split a batch into several instanced draws.
    #[must_use]
    pub(crate) fn batch_counts(&self) -> [usize; 4] {
        array::from_fn(|index| {
            self.instances
                .batches
                .iter()
                .filter(|(key, batch)| key.0 % 4 == index && batch.has_instances())
                .count()
        })
    }
}

pub(crate) struct StreamingPreparation {
    pub buffers: Vec<(Buffer, Buffer)>,
    pub uploads: usize,
}
