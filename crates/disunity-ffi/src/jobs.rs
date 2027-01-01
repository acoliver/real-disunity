//! C# jobs on the engine's shared job pool. The managed scheduler keeps its queue, worker limit
//! and worker indexes, and asks for one pool job per job part.
use crate::{DisunityResult, abi::DisunityErrorReason, signal_stack::release_small_signal_stack};
use std::panic::{AssertUnwindSafe, catch_unwind};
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
    let workers = match guard(|| JobSystem::shared().background_threads()) {
        Ok(workers) => u32::try_from(workers).unwrap_or(u32::MAX),
        Err(error) => return error,
    };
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
    match guard(|| {
        JobSystem::shared().background(move || {
            // A null reference in a job must reach .NET's handler, which needs more than Rust's stack.
            release_small_signal_stack();
            // SAFETY: the caller guarantees `callback` is callable from any thread.
            unsafe { callback(worker) };
        })
    }) {
        Ok(_) => DisunityResult::ok(),
        Err(error) => error,
    }
}

/// Runs `operation`, turning a panic into an error result so that none crosses the C boundary.
fn guard<T>(operation: impl FnOnce() -> T) -> Result<T, DisunityResult> {
    catch_unwind(AssertUnwindSafe(operation))
        .map_err(|_| DisunityResult::error(DisunityErrorReason::Faulted as u64))
}

#[cfg(test)]
mod tests {
    use super::{DisunityErrorReason, guard};

    #[test]
    fn ffi_guard_turns_panics_into_error_and_returns_normal_values() {
        assert_eq!(guard(|| 42), Ok(42));
        let panicked: Result<(), _> = guard(|| panic!("submit panic"));
        let error = panicked.unwrap_err();
        assert_eq!(error.code, crate::result_code::ERROR);
        assert_eq!(error.detail, DisunityErrorReason::Faulted as u64);
    }
}
