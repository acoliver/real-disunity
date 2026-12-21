//! The freeing thread frees what it is handed off the caller, frees everything before the
//! retirement goes away, and never makes the caller wait.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

use super::{Retirement, WAITING};

/// Records the thread that frees it, after waiting for `gate` when it has one.
struct Probe {
    freed_on: Arc<Mutex<Vec<ThreadId>>>,
    gate: Option<(Sender<()>, Receiver<()>)>,
}

impl Drop for Probe {
    fn drop(&mut self) {
        if let Some((entered, release)) = self.gate.take() {
            entered
                .send(())
                .expect("the test waits for the freeing thread");
            // A bounded wait, so a retirement that frees on the caller fails instead of hanging.
            let _released = release.recv_timeout(std::time::Duration::from_secs(5));
        }
        self.freed_on
            .lock()
            .expect("no probe panics")
            .push(std::thread::current().id());
    }
}

fn probe(freed_on: &Arc<Mutex<Vec<ThreadId>>>) -> Probe {
    Probe {
        freed_on: Arc::clone(freed_on),
        gate: None,
    }
}

#[test]
fn retired_values_are_freed_off_the_caller_and_all_before_the_retirement_goes() {
    let freed_on = Arc::new(Mutex::new(Vec::new()));
    let mut retirement = Retirement::default();
    for _ in 0..3 {
        retirement.retire(probe(&freed_on));
    }
    drop(retirement);
    let freed_on = freed_on.lock().expect("no probe panics");
    assert_eq!(freed_on.len(), 3);
    let caller = std::thread::current().id();
    assert!(freed_on.iter().all(|&thread| thread != caller));
}

#[test]
fn a_full_queue_frees_on_the_caller_without_waiting() {
    let freed_on = Arc::new(Mutex::new(Vec::new()));
    let mut retirement = Retirement::default();
    let (entered_sender, entered) = channel();
    let (release, release_receiver) = channel();
    retirement.retire(Probe {
        freed_on: Arc::clone(&freed_on),
        gate: Some((entered_sender, release_receiver)),
    });
    // The freeing thread is now inside the first probe's drop, so the queue holds what follows.
    entered
        .recv()
        .expect("the freeing thread starts on the first value");
    for _ in 0..=WAITING {
        retirement.retire(probe(&freed_on));
    }
    let caller = std::thread::current().id();
    let on_caller = |freed: &[ThreadId]| freed.iter().filter(|&&id| id == caller).count();
    assert_eq!(on_caller(&freed_on.lock().expect("no probe panics")), 1);
    assert_eq!(retirement.retired, 1 + WAITING);
    release.send(()).expect("the freeing thread waits");
    drop(retirement);
    assert_eq!(freed_on.lock().expect("no probe panics").len(), WAITING + 2);
}
