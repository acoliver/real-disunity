//! A gate a test closes to hold the render work of a frame, so it can observe what the rest of
//! the viewer does in the meantime.
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long a held frame waits before it gives up, so a test that forgets to open the gate fails
/// instead of hanging.
const GIVE_UP: Duration = Duration::from_secs(30);

#[derive(Clone, Default)]
pub(crate) struct Gate(Arc<State>);

#[derive(Default)]
struct State {
    open: Mutex<bool>,
    changed: Condvar,
    arrivals: Mutex<u64>,
    arrived: Condvar,
}

impl Gate {
    /// A gate that holds every frame until [`Gate::open`].
    pub(crate) fn closed() -> Self {
        Self::default()
    }

    pub(crate) fn open(&self) {
        *self.0.open.lock().unwrap() = true;
        self.0.changed.notify_all();
    }

    /// Called by the frame's render work: records the arrival, then waits for the gate to open.
    pub(crate) fn pass(&self) {
        *self.0.arrivals.lock().unwrap() += 1;
        self.0.arrived.notify_all();
        let deadline = Instant::now() + GIVE_UP;
        let mut open = self.0.open.lock().unwrap();
        while !*open {
            let left = deadline
                .checked_duration_since(Instant::now())
                .expect("the test never opened the render gate");
            open = self.0.changed.wait_timeout(open, left).unwrap().0;
        }
    }

    /// Waits until `count` frames have reached the gate, and fails the test if they do not.
    pub(crate) fn wait_for_arrivals(&self, count: u64) {
        let deadline = Instant::now() + GIVE_UP;
        let mut arrivals = self.0.arrivals.lock().unwrap();
        while *arrivals < count {
            let left = deadline
                .checked_duration_since(Instant::now())
                .expect("no frame reached the render gate");
            arrivals = self.0.arrived.wait_timeout(arrivals, left).unwrap().0;
        }
    }

    /// Number of frames that have reached the gate, including frames that passed while open.
    pub(crate) fn arrivals(&self) -> u64 {
        *self.0.arrivals.lock().unwrap()
    }

    /// Opens the gate after `delay` on another thread, and reports through the returned flag
    /// whether it has. A test whose frame call returns while the flag is clear saw a frame
    /// return before the render work finished.
    pub(crate) fn open_after(&self, delay: Duration) -> Arc<std::sync::atomic::AtomicBool> {
        let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (gate, flag) = (self.clone(), Arc::clone(&opened));
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            gate.open();
        });
        opened
    }
}
