use super::{Arc, AtomicBool, Mutex, Ordering, Rc};

type Waker = Arc<dyn Fn() + Send + Sync>;
pub(super) trait Service {
    fn shutdown(&self);
    fn has_ready(&self) -> bool;
}
#[derive(Default)]
pub(super) struct Wake {
    pending: AtomicBool,
    waker: Mutex<Option<Waker>>,
}
impl Wake {
    pub fn notify(&self) {
        self.pending.store(true, Ordering::Release);
        let waker = self
            .waker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(waker) = waker {
            waker();
        }
    }
}
#[derive(Default)]
pub(in crate::retained) struct WorkServices {
    pub(super) wake: Arc<Wake>,
    services: Vec<std::rc::Weak<dyn Service>>,
    pub(super) closed: bool,
}
impl WorkServices {
    pub(super) fn register(&mut self, service: &Rc<dyn Service>) {
        self.services.retain(|service| service.strong_count() > 0);
        self.services.push(Rc::downgrade(service));
    }
    pub(in crate::retained) fn set_waker(&self, waker: Waker) {
        let notify = waker.clone();
        *self
            .wake
            .waker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(waker);
        // Checked after the waker is stored, so a notification from before it is not lost.
        if self.wake.pending.load(Ordering::Acquire) {
            notify();
        }
    }
    pub(in crate::retained) fn take_ready(&self) -> bool {
        self.wake.pending.swap(false, Ordering::AcqRel)
            && self
                .services
                .iter()
                .filter_map(std::rc::Weak::upgrade)
                .any(|service| service.has_ready())
    }
    pub(in crate::retained) fn shutdown(&mut self) {
        self.closed = true;
        for service in self
            .services
            .drain(..)
            .filter_map(|service| service.upgrade())
        {
            service.shutdown();
        }
        *self
            .wake
            .waker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.wake.pending.store(false, Ordering::Release);
    }
}
impl Drop for WorkServices {
    fn drop(&mut self) {
        self.shutdown();
    }
}
