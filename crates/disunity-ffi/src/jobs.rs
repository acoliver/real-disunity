//! C# jobs on the engine's shared job pool. The managed scheduler keeps its queue, worker limit
//! and worker indexes, and asks for one pool job per job part.
use crate::{DisunityResult, signal_stack::release_small_signal_stack};
use worldrunner_jobs::JobSystem;

/// Writes how many C# job parts the shared pool can run at once.
///
/// # Safety
/// `output` is writable for one count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_job_workers(output: *mut u32) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    let workers = u32::try_from(JobSystem::shared().background_threads()).unwrap_or(u32::MAX);
    // SAFETY: `output` is writable for one count, as checked above.
    unsafe { *output = workers };
    DisunityResult::ok()
}

/// Calls `callback` once with `worker` on a background thread of the shared pool.
///
/// # Safety
/// `callback` may be called from any thread, stays valid for the life of the process and does
/// not unwind.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_job_submit(
    callback: Option<unsafe extern "C" fn(u32)>,
    worker: u32,
) -> DisunityResult {
    let Some(callback) = callback else {
        return DisunityResult::invalid_argument();
    };
    drop(JobSystem::shared().background(move || {
        // A null reference in a job must reach .NET's handler, which needs more than Rust's stack.
        release_small_signal_stack();
        // SAFETY: the caller guarantees `callback` is callable from any thread.
        unsafe { callback(worker) };
    }));
    DisunityResult::ok()
}
