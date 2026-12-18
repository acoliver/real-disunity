//! The one lock that orders every wgpu instance, adapter and device the play crate sets up.
//!
//! The Vulkan loader and driver crash when two threads enumerate physical devices or create a
//! device in one process at the same time: an adapter request on one thread raced
//! `vkGetDeviceProcAddr` of a device creation on another and the process took SIGSEGV (hub issue
//! 46b9644e34f4). Every play path that makes an instance, requests an adapter or requests a
//! device holds a [`VulkanSetup`] while it does. The guard orders setup only. A device in use is
//! not covered and runs concurrently as before.
//!
//! The lock is not re-entrant. Code that holds a [`VulkanSetup`] calls only functions that take
//! the guard as an argument and never one that acquires it again.

use std::sync::{Mutex, MutexGuard, PoisonError};

static VULKAN_SETUP: Mutex<()> = Mutex::new(());

/// Proof that the holder is the only thread setting up a wgpu instance, adapter or device.
pub(crate) struct VulkanSetup {
    _held: MutexGuard<'static, ()>,
}

impl VulkanSetup {
    /// Waits for any other setup in this process to finish, then holds the lock until dropped. A
    /// setup that panicked leaves nothing behind to protect, so a poisoned lock is taken as is.
    pub(crate) fn acquire() -> Self {
        Self {
            _held: VULKAN_SETUP.lock().unwrap_or_else(PoisonError::into_inner),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn setups_on_many_threads_never_overlap() {
        let inside = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..50 {
                        let _setup = VulkanSetup::acquire();
                        assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0);
                        std::thread::yield_now();
                        inside.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
    }

    #[test]
    fn a_setup_that_panicked_does_not_block_the_next() {
        let panicked = std::thread::spawn(|| {
            let _setup = VulkanSetup::acquire();
            panic!("setup failed");
        })
        .join();
        assert!(panicked.is_err());
        drop(VulkanSetup::acquire());
    }
}
