//! Errors crossing the script boundary. Script faults must surface as data,
//! never as panics across the Lua/Rust boundary.

use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Every failure mode of the script host, distinguished so callers can react
/// to budget exhaustion differently from a parse error in a shipped chunk.
#[derive(Debug)]
pub enum ScriptError {
    /// The chunk failed to compile; `line` is the Lua-side line number.
    Parse {
        chunk: String,
        line: i32,
        message: String,
    },
    /// The chunk ran and raised a Lua error.
    Runtime {
        chunk: String,
        line: i32,
        message: String,
    },
    /// A hook exceeded its per-fire instruction budget and was halted.
    BudgetExceeded { chunk: String, budget: u32 },
    /// The Lua state reached its memory limit.
    Memory { message: String },
    /// Script code reached for something the sandbox contract withholds.
    Sandbox { message: String },
    /// A `UserData` handle was used after the world it named is gone.
    HandleInvalid { handle: String },
    /// An original script's patches were refused; nothing was loaded.
    Patch(crate::patches::PatchError),
    /// A panic left a scheduler or loader in an unusable state.
    Poisoned { what: &'static str },
    /// A scheduler key names an entry missing from its clock queue.
    SchedulerIndexMissing { clock: usize, wake: u64 },
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse {
                chunk,
                line,
                message,
            } => {
                write!(f, "{chunk}:{line}: parse error: {message}")
            }
            Self::Runtime {
                chunk,
                line,
                message,
            } => {
                write!(f, "{chunk}:{line}: runtime error: {message}")
            }
            Self::BudgetExceeded { chunk, budget } => {
                write!(f, "{chunk}: instruction budget of {budget} exceeded")
            }
            Self::Memory { message } => write!(f, "memory limit reached: {message}"),
            Self::Sandbox { message } => write!(f, "sandbox violation: {message}"),
            Self::HandleInvalid { handle } => {
                write!(f, "handle {handle} is invalid (world unloaded)")
            }
            Self::Patch(error) => write!(f, "{error}"),
            Self::Poisoned { what } => write!(f, "an earlier panic left the {what} state unusable"),
            Self::SchedulerIndexMissing { clock, wake } => write!(
                f,
                "scheduler index names a missing queue entry at clock {clock}, wake time {wake}"
            ),
        }
    }
}

impl std::error::Error for ScriptError {}

pub(crate) fn lock<'a, T>(
    mutex: &'a Mutex<T>,
    what: &'static str,
) -> Result<MutexGuard<'a, T>, ScriptError> {
    mutex.lock().map_err(|_| ScriptError::Poisoned { what })
}

/// Recover host module maps and record queues because each mutation leaves a valid collection.
/// Budget locks hold counters, limits, and the active coroutine stack; a panic leaves each value
/// valid to inspect or replace, and none carries scheduler or loader invariants across mutations.
pub(crate) fn recover_lock<T>(result: std::sync::LockResult<T>) -> T {
    result.unwrap_or_else(PoisonError::into_inner)
}

impl From<crate::patches::PatchError> for ScriptError {
    fn from(error: crate::patches::PatchError) -> Self {
        Self::Patch(error)
    }
}

impl From<mlua::Error> for ScriptError {
    fn from(error: mlua::Error) -> Self {
        match error {
            mlua::Error::SyntaxError { message, .. } => Self::Parse {
                chunk: "<chunk>".into(),
                line: 0,
                message: message.to_string(),
            },
            mlua::Error::MemoryError(message) => Self::Memory { message },
            mlua::Error::RuntimeError(message) => Self::Runtime {
                chunk: "<chunk>".into(),
                line: 0,
                message,
            },
            other => Self::Runtime {
                chunk: "<chunk>".into(),
                line: 0,
                message: other.to_string(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::{ScriptError, lock};

    #[test]
    fn poisoned_lock_returns_a_named_unusable_state_error() {
        let mutex = Arc::new(Mutex::new(()));
        let worker = std::thread::spawn({
            let mutex = Arc::clone(&mutex);
            move || {
                let _guard = mutex.lock().unwrap();
                panic!("poison the mutex");
            }
        });
        assert!(worker.join().is_err());
        let error = lock(&mutex, "scheduler").expect_err("lock is poisoned");
        assert_eq!(
            error.to_string(),
            "an earlier panic left the scheduler state unusable"
        );
        assert!(matches!(error, ScriptError::Poisoned { what: "scheduler" }));
    }
}
