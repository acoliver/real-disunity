//! Frees what a build no longer keeps on a thread of its own. Replacing the previous build's
//! lists frees their stamps, effects and the last references to the material snapshots they
//! captured, which cost the thread that builds about 5% of a steady Old World update.

use std::marker::PhantomData;

/// How many retired batches may wait for the freeing thread before a build frees one itself.
const WAITING: usize = 4;

/// Hands values to a thread that frees them, started on first use.
pub(super) struct Retirement<T: Send + 'static> {
    values: PhantomData<T>,
    /// Batches handed to the freeing thread.
    #[cfg(test)]
    pub(super) retired: usize,
}

impl<T: Send + 'static> Default for Retirement<T> {
    fn default() -> Self {
        Self {
            values: PhantomData,
            #[cfg(test)]
            retired: 0,
        }
    }
}

impl<T: Send + 'static> Retirement<T> {
    /// Stub: frees `value` here.
    pub(super) fn retire(&mut self, value: T) {
        drop(value);
    }
}

#[cfg(test)]
mod tests;
