//! The wait for the GPU that [`OffscreenHost::settle`](super::OffscreenHost::settle) and a
//! waiting reclaim share.

use std::time::{Duration, Instant};

use worldrunner_render_program::runtime::ProgramRuntime;

/// The longest [`wait_and_collect`] waits, after the GPU, for the completion to be recorded.
const RECORD_TIMEOUT: Duration = Duration::from_secs(30);

/// Waits for the GPU to finish every submission so far and for that completion to be recorded,
/// then frees the released storage recorded as complete. `spans` is dropped between the wait and
/// the collection, so a caller can time the wait alone. A failed wait is printed; storage still
/// without a record stays counted until a later collection.
pub(super) fn wait_and_collect(runtime: &ProgramRuntime, spans: impl Sized) {
    let authority = runtime.authority();
    let device = runtime.device();
    // Waiting covers only work the lane has handed to the queue.
    let _ = authority.wait_submitted();
    let serial = authority.submitted_serial();
    let waited = device.poll(wgpu::PollType::wait_indefinitely());
    // Another thread's poll may have taken the completion and not yet run the callback that
    // records it, so this thread's wait can return before the record exists.
    let recorded = waited.and_then(|_| {
        let deadline = Instant::now() + RECORD_TIMEOUT;
        authority.await_completion_record(device, serial, deadline)
    });
    if let Err(error) = recorded {
        eprintln!("[gpu] waiting for submission {serial} failed: {error}");
    }
    drop(spans);
    // Frees only recorded completions, so it is safe after a failed wait too.
    runtime.collect();
}
