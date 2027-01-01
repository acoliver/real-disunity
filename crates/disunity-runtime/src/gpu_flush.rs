//! The synchronous GPU flush. A host registers a closure that executes the offscreen work scripts
//! recorded, dispatches included; the managed engine calls it when a script reads a result back,
//! so the results exist when the read returns. The host calls it too, with
//! [`DisunityHost::flush_pending_dispatches`], before it takes a frame whose work holds a
//! dispatch.
//!
//! The closure runs inside the call that started the flush, with no lock of the engine held,
//! so [`GpuFlush`] can call the engine image that holds the world.
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::{DisunityHost, HostError, native};

type R = native::DisunityResult;

/// What a flush does: runs the pending work and writes results. The managed engine logs an error
/// and the managed call that asked for the flush goes on without the results. A flush the host
/// started returns the error to the host.
pub type GpuFlushHandler = Box<dyn FnMut(&mut GpuFlush<'_>) -> Result<(), String>>;

/// The function the engine image calls to flush; see `disunity_gpu_flush_register`.
type Trampoline = unsafe extern "C" fn(u64, u64, *mut u8, u32, *mut u32) -> R;

/// What a flush handler can do to the world being flushed. The handler reads the same world that
/// managed code updated, including any writes made earlier in this flush.
pub struct GpuFlush<'a> {
    pub(crate) world: u64,
    _flush: std::marker::PhantomData<&'a ()>,
}

impl GpuFlush<'_> {
    /// The ABI handle of the world being flushed.
    pub fn world(&self) -> u64 {
        self.world
    }

    /// Turns a failed result into the error with the world's own message.
    pub(crate) fn check(&self, result: R) -> Result<(), HostError> {
        if result.code == 0 {
            return Ok(());
        }
        let mut owned = native::DisunityBuffer::default();
        // SAFETY: owned is one writable buffer descriptor for this synchronous error transfer.
        let taken = unsafe { crate::ffi::buffers::disunity_error_take(self.world, &mut owned) };
        if taken.code != 0 {
            return Err(HostError::Abi(taken.code));
        }
        let mut bytes = vec![0; owned.length as usize];
        let mut written = 0;
        // SAFETY: bytes owns the transferred length; written is one writable local output word.
        let copied = unsafe {
            crate::ffi::buffers::disunity_buffer_copy(
                owned.handle,
                bytes.as_mut_ptr(),
                owned.length,
                &mut written,
            )
        };
        let freed = crate::ffi::buffers::disunity_buffer_free(owned.handle);
        if copied.code != 0 || freed.code != 0 || written != owned.length {
            return Err(HostError::Abi(2));
        }
        Err(HostError::Native {
            code: result.code,
            reason: crate::decode_reason(result.detail),
            message: String::from_utf8_lossy(&bytes).into_owned(),
        })
    }
}

/// The registered handler. The engine image holds a pointer to it, so it lives on the heap until
/// the host replaces or drops it.
pub(crate) struct FlushContext {
    handler: GpuFlushHandler,
}

unsafe extern "C" fn trampoline(
    world: u64,
    user: u64,
    message: *mut u8,
    capacity: u32,
    length: *mut u32,
) -> R {
    // SAFETY: `user` is the context pointer registered for this world, alive until the host
    // unregisters it, and the engine image calls this on the thread of the flush. The reference is
    // exclusive: the engine image refuses a flush of a world started inside that world's flush, a
    // host runs one world at a time, and it reaches the context only through its raw pointer.
    let context = unsafe { &mut *(user as *mut FlushContext) };
    let mut flush = GpuFlush {
        world,
        _flush: std::marker::PhantomData,
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| (context.handler)(&mut flush)));
    let text = match outcome {
        Ok(Ok(())) => return native::DisunityResult { code: 0, detail: 0 },
        Ok(Err(text)) => text,
        Err(_) => "the flush handler panicked".to_owned(),
    };
    let kept = text.len().min(capacity as usize);
    // SAFETY: the engine image passes a buffer of `capacity` bytes and a length to write.
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), message, kept);
        *length = u32::try_from(kept).unwrap_or(0);
    }
    native::DisunityResult { code: 3, detail: 0 }
}

impl DisunityHost {
    /// Sets the handler a flush calls, replacing the one set before. The managed engine flushes
    /// when a script reads back a compute buffer or a kernel's thread group size, and the host
    /// with [`Self::flush_pending_dispatches`]; the handler takes the pending work
    /// ([`GpuFlush::snapshot`]) and executes it. A handler that
    /// returns an error does not fail the managed call: the engine logs the text once per
    /// distinct text and the call goes on with the contents the CPU holds. Without a handler a flush does nothing and a compute buffer keeps the
    /// contents the CPU wrote.
    ///
    /// The handler applies to the world of the running slice and to the worlds of later slices,
    /// including a slice whose managed code reads back results while it loads.
    pub fn set_gpu_flush(&mut self, handler: GpuFlushHandler) -> Result<(), HostError> {
        let context = Box::into_raw(Box::new(FlushContext { handler }));
        if let Err(error) = self.register_everywhere(context) {
            // SAFETY: the engine image never kept this pointer, or was told to forget it.
            drop(unsafe { Box::from_raw(context) });
            return Err(error);
        }
        let old = std::mem::replace(&mut self.gpu_flush, context);
        if !old.is_null() {
            // SAFETY: the pointer came from `Box::into_raw` and the engine image now holds the
            // new one. No flush is running: `&mut self` rules out a call on this host that
            // could have started one.
            drop(unsafe { Box::from_raw(old) });
        }
        Ok(())
    }

    /// Runs the handler now when the pending offscreen work holds a compute dispatch, so that
    /// all the pending work has executed when this returns. A host calls it before it takes a
    /// frame's work, because only a flush runs a dispatch. Without a handler it does nothing.
    ///
    /// # Errors
    /// Fails without a world, and with the handler's text when the handler fails.
    pub fn flush_pending_dispatches(&mut self) -> Result<(), HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        let result = crate::ffi::gpu_flush::flush_gpu_dispatches(world);
        if result.code == 0 {
            Ok(())
        } else {
            Err(self.native_error(result))
        }
    }

    /// Whether the pending offscreen work holds a compute dispatch.
    ///
    /// # Errors
    /// Fails without a world.
    pub fn has_pending_dispatch(&self) -> Result<bool, HostError> {
        let world = self.world.ok_or(HostError::NoWorld)?;
        crate::ffi::gpu_flush::gpu_dispatch_pending(world)
            .map_err(|error| crate::graphics_snapshot::refused(&error))
    }

    /// Registers the context for worlds made later and for the running world.
    fn register_everywhere(&self, context: *mut FlushContext) -> Result<(), HostError> {
        self.register_default(context)?;
        if let Some(world) = self.world {
            self.register_flush(world, context)?;
        }
        Ok(())
    }

    fn register_default(&self, context: *mut FlushContext) -> Result<(), HostError> {
        let register: unsafe extern "C" fn(Option<Trampoline>, u64) -> R =
            crate::ffi::gpu_flush::disunity_gpu_flush_register_default;
        let callback = (!context.is_null()).then_some(trampoline as Trampoline);
        // SAFETY: the callback pointer and context are registered as a pair; null disables both.
        let result = unsafe { register(callback, context as u64) };
        if result.code == 0 {
            Ok(())
        } else {
            Err(HostError::Abi(result.code))
        }
    }

    /// Registers the context (or nothing, for null) with the engine image for `world`.
    fn register_flush(&self, world: u64, context: *mut FlushContext) -> Result<(), HostError> {
        let register: unsafe extern "C" fn(u64, Option<Trampoline>, u64) -> R =
            crate::ffi::gpu_flush::disunity_gpu_flush_register;
        let callback = (!context.is_null()).then_some(trampoline as Trampoline);
        // SAFETY: world is live; the callback and stable boxed context are registered together.
        let result = unsafe { register(world, callback, context as u64) };
        if result.code == 0 {
            Ok(())
        } else {
            Err(self.native_error(result))
        }
    }

    /// Removes the handler from the world before it is unloaded.
    pub(crate) fn detach_gpu_flush(&self, world: u64) {
        if !self.gpu_flush.is_null() {
            let _ = self.register_flush(world, std::ptr::null_mut());
        }
    }

    /// Frees the handler when the host goes away, after the engine image forgets it.
    pub(crate) fn free_gpu_flush(&mut self) {
        let context = std::mem::replace(&mut self.gpu_flush, std::ptr::null_mut());
        if !context.is_null() {
            let _ = self.register_default(std::ptr::null_mut());
            // SAFETY: detached from every world first, and the pointer came from `Box::into_raw`.
            drop(unsafe { Box::from_raw(context) });
        }
    }
}
