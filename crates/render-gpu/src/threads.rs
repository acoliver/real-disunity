//! Starting the renderer's own threads in the main thread's quality-of-service class.
//!
//! A `std::thread` starts in the default class while the application's main thread is
//! user-interactive, so under CPU contention the scheduler can run other processes ahead of the
//! threads the main thread waits on. `pthread_set_qos_class_self_np` is unsafe, which this crate
//! forbids; a serial dispatch queue with a user-interactive attribute runs a body on a thread of
//! that class through a safe API. A serial queue runs one block at a time and overcommits, so
//! each started body gets a thread of its own.

/// Runs `body` on a new thread named `name`, in the user-interactive class where the platform
/// has one. Panics when the operating system cannot start the thread.
#[cfg(target_vendor = "apple")]
pub(crate) fn start(name: String, body: impl FnOnce() + Send + 'static) {
    use dispatch2::{DispatchQoS, DispatchQueue, DispatchQueueAttr};
    use objc2_foundation::{NSString, NSThread};
    let attribute = DispatchQueueAttr::with_qos_class(None, DispatchQoS::UserInteractive, 0);
    DispatchQueue::new(&name, Some(&attribute)).exec_async(move || {
        let thread = NSThread::currentThread();
        thread.setName(Some(&NSString::from_str(&name)));
        body();
        // The worker returns to libdispatch's pool.
        thread.setName(None);
    });
}

/// Runs `body` on a new thread named `name`, in the user-interactive class where the platform
/// has one. Panics when the operating system cannot start the thread.
#[cfg(not(target_vendor = "apple"))]
pub(crate) fn start(name: String, body: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(name)
        .spawn(body)
        .unwrap_or_else(|error| panic!("start a render thread: {error}"));
}
