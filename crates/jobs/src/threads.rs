//! Platform thread startup for worker pools and the renderer submission lane.
//!
//! A `std::thread` starts in the default class while the application's main thread is
//! user-interactive, so under CPU contention the scheduler can run other processes ahead of the
//! threads the main thread waits on. `pthread_set_qos_class_self_np` is unsafe, which this crate
//! forbids; a serial dispatch queue with a user-interactive attribute runs a body on a thread of
//! that class through a safe API. A serial queue runs one block at a time and overcommits, so
//! each started body gets a thread of its own.

/// Starts a named thread using the platform's default scheduling class.
#[cfg(not(target_vendor = "apple"))]
pub fn start(name: String, body: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(name)
        .spawn(body)
        .unwrap_or_else(|error| panic!("start a worker thread: {error}"));
}

/// Starts a named thread in the platform's user-interactive class.
#[cfg(target_vendor = "apple")]
pub fn start(name: String, body: impl FnOnce() + Send + 'static) {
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

/// Starts a named thread in the platform's default scheduling class.
#[cfg(target_vendor = "apple")]
pub(crate) fn start_default(name: String, body: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(name)
        .spawn(body)
        .unwrap_or_else(|error| panic!("start an I/O thread: {error}"));
}

/// Starts a named thread in the platform's default scheduling class.
#[cfg(not(target_vendor = "apple"))]
pub(crate) fn start_default(name: String, body: impl FnOnce() + Send + 'static) {
    start(name, body);
}
