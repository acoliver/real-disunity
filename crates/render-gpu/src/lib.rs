//! Low-level GPU services independent of scenes, content containers and window systems.
pub mod adapter_memory;
pub mod attachment;
#[cfg(test)]
mod capture_configuration_tests;
#[cfg(test)]
mod capture_tests;
pub mod census;
pub mod configuration;
#[cfg(test)]
mod configuration_tests;
pub mod device;
pub mod flight;
pub mod resource;
pub mod submission;
#[cfg(test)]
mod submission_busy_tests;
#[cfg(test)]
mod submission_tests;
pub mod surface;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod texture;
#[cfg(any(test, feature = "test-support"))]
pub mod tolerance_test_support;
pub mod volume;

pub mod store;
pub use store::CanonicalTextureStore;

use std::sync::{LockResult, MutexGuard};

pub(crate) trait PoisonedMutexGuard<'a, T> {
    fn into_inner_or_poison(self) -> MutexGuard<'a, T>;
}

impl<'a, T> PoisonedMutexGuard<'a, T> for LockResult<MutexGuard<'a, T>> {
    fn into_inner_or_poison(self) -> MutexGuard<'a, T> {
        self.unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
