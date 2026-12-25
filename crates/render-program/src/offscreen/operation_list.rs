//! Backing storage for ordered operations, returned once a packet no longer needs it.

use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, Weak};

#[cfg(feature = "unity")]
use std::sync::Arc;
use worldrunner_render_post::contracts::TypedOperation;

#[cfg(feature = "unity")]
#[derive(Clone, Default)]
pub(crate) struct OperationStorage(Arc<Mutex<Vec<TypedOperation>>>);

#[cfg(feature = "unity")]
impl OperationStorage {
    pub(crate) fn take(&self) -> OperationList {
        OperationList {
            operations: std::mem::take(
                &mut *self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            ),
            storage: Arc::downgrade(&self.0),
        }
    }

    pub(crate) fn recycle(&self, mut operations: Vec<TypedOperation>) {
        operations.clear();
        let mut spare = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if spare.capacity() < operations.capacity() {
            std::mem::swap(&mut *spare, &mut operations);
        }
    }
}

/// One packet owns the operations. The producer retains at most one empty allocation.
#[derive(Default)]
pub(crate) struct OperationList {
    operations: Vec<TypedOperation>,
    storage: Weak<Mutex<Vec<TypedOperation>>>,
}

impl Deref for OperationList {
    type Target = Vec<TypedOperation>;

    fn deref(&self) -> &Self::Target {
        &self.operations
    }
}

impl DerefMut for OperationList {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.operations
    }
}

#[cfg(feature = "unity")]
impl OperationList {
    pub(crate) fn storage(&self) -> Option<OperationStorage> {
        self.storage.upgrade().map(OperationStorage)
    }
}

impl Drop for OperationList {
    fn drop(&mut self) {
        if let Some(storage) = self.storage.upgrade() {
            // Release the payload at the existing admission or discard point, before taking
            // the lock. Only empty backing storage can cross back to the producer.
            self.operations.clear();
            let mut spare = storage
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if spare.capacity() < self.operations.capacity() {
                std::mem::swap(&mut *spare, &mut self.operations);
            }
        }
    }
}
