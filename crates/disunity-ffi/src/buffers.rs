//! Explicit ownership for diagnostic bytes, independent of world lifetime.
use crate::abi::{DisunityResult, result_code};
use std::collections::BTreeMap;
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
};

static BUFFERS: Mutex<BTreeMap<u64, Box<[u8]>>> = Mutex::new(BTreeMap::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DisunityBuffer {
    pub handle: u64,
    pub length: u32,
}

/// Copies the last diagnostic into independently owned storage.
/// # Safety
/// `output` is writable for one buffer descriptor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_error_take(
    world: u64,
    output: *mut DisunityBuffer,
) -> DisunityResult {
    if output.is_null() {
        return DisunityResult::invalid_argument();
    }
    let Ok(message) = crate::store::last_error(world) else {
        return DisunityResult::invalid_handle();
    };
    let bytes = message.unwrap_or_default().into_bytes().into_boxed_slice();
    let Ok(length) = u32::try_from(bytes.len()) else {
        return DisunityResult {
            code: result_code::BUDGET,
            detail: 0,
        };
    };
    let Ok(handle) = NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
    else {
        return DisunityResult {
            code: result_code::BUDGET,
            detail: 0,
        };
    };
    // The map is complete between its single insert and remove calls.
    BUFFERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(handle, bytes);
    // SAFETY: The caller guarantees `output` is writable for one descriptor, and the null check above rejects null.
    unsafe { *output = DisunityBuffer { handle, length } };
    DisunityResult::ok()
}

/// No partial copies. A capacity probe returns BUDGET and the required byte count.
/// # Safety
/// `output` is writable for capacity bytes, `written` for one u32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn disunity_buffer_copy(
    handle: u64,
    output: *mut u8,
    capacity: u32,
    written: *mut u32,
) -> DisunityResult {
    if written.is_null() || (output.is_null() && capacity != 0) {
        return DisunityResult::invalid_argument();
    }
    // The map is complete between its single insert and remove calls.
    let buffers = BUFFERS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(bytes) = buffers.get(&handle) else {
        return DisunityResult::invalid_handle();
    };
    let Ok(length) = u32::try_from(bytes.len()) else {
        return DisunityResult {
            code: result_code::BUDGET,
            detail: 0,
        };
    };
    // SAFETY: The caller guarantees `written` is writable for one u32, and the null check above rejects null.
    unsafe { *written = length };
    if bytes.len() > capacity as usize {
        return DisunityResult {
            code: result_code::BUDGET,
            detail: 0,
        };
    }
    if !bytes.is_empty() {
        // SAFETY: The capacity check proves `output` has room for `bytes`, the initial check rejects null for nonzero capacity, and `bytes` stays alive under the map lock.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), output, bytes.len()) };
    }
    DisunityResult::ok()
}

#[unsafe(no_mangle)]
pub extern "C" fn disunity_buffer_free(handle: u64) -> DisunityResult {
    // The map is complete between its single insert and remove calls.
    if BUFFERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&handle)
        .is_some()
    {
        DisunityResult::ok()
    } else {
        DisunityResult::invalid_handle()
    }
}
