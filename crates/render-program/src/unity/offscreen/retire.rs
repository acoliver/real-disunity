//! Frees what a build no longer keeps on a thread of its own. Replacing the previous build's
//! lists frees their stamps, effects and the last references to the material snapshots they
//! captured, which cost the thread that builds about 5% of a steady Old World update.

use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;

/// How many retired batches may wait for the freeing thread before a build frees one itself.
const WAITING: usize = 4;

/// Hands values to a thread that frees them, started on first use. A build never waits for
/// it: when the thread is behind, or cannot start, the caller frees the value itself. Dropping
/// the retirement waits until the thread has freed everything it was handed.
pub(super) struct Retirement<T: Send + 'static> {
    sender: Option<SyncSender<T>>,
    worker: Option<JoinHandle<()>>,
    /// Batches handed to the freeing thread.
    #[cfg(test)]
    pub(super) retired: usize,
}

impl<T: Send + 'static> Default for Retirement<T> {
    fn default() -> Self {
        Self {
            sender: None,
            worker: None,
            #[cfg(test)]
            retired: 0,
        }
    }
}

impl<T: Send + 'static> Retirement<T> {
    /// Hands `value` to the freeing thread, or frees it here when the thread is behind by
    /// [`WAITING`] batches or cannot start.
    pub(super) fn retire(&mut self, value: T) {
        let Some(sender) = self.sender() else {
            drop(value);
            return;
        };
        match sender.try_send(value) {
            Ok(()) => {
                #[cfg(test)]
                {
                    self.retired += 1;
                }
            }
            Err(TrySendError::Full(value) | TrySendError::Disconnected(value)) => drop(value),
        }
    }

    fn sender(&mut self) -> Option<&SyncSender<T>> {
        if self.sender.is_none() {
            let (sender, receiver) = sync_channel::<T>(WAITING);
            let worker = std::thread::Builder::new()
                .name("offscreen-retire".into())
                .spawn(move || receiver.into_iter().for_each(drop))
                .ok()?;
            self.sender = Some(sender);
            self.worker = Some(worker);
        }
        self.sender.as_ref()
    }
}

impl<T: Send + 'static> Drop for Retirement<T> {
    fn drop(&mut self) {
        // Closing the channel ends the thread once it has freed what it holds.
        self.sender = None;
        if let Some(worker) = self.worker.take() {
            let _finished = worker.join();
        }
    }
}

#[cfg(test)]
mod tests;
