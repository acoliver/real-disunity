// Standalone CPU harness. Only the unavailable frame, renderer and Session boundaries are modeled.
extern crate self as worldrunner_render_gpu;
extern crate self as worldrunner_render_post;

use std::cell::{Cell, RefCell};

#[path = "paired_frame.rs"]
mod active_paired_frame;
#[path = "slot_handoff_paired_frame.rs"]
mod paired_frame;
#[path = "paired_frame/slot_tests.rs"]
mod slot_tests;

#[derive(Debug, PartialEq, Eq)]
pub enum ViewerError {
    Driver(String),
}

pub mod flight {
    #[derive(Debug, PartialEq, Eq)]
    pub struct CompletionTicket(pub u64);
}

pub mod contracts {
    use std::{cell::Cell, rc::Rc};

    #[derive(Debug)]
    pub struct PairedMaps<const N: usize> {
        pub id: u64,
        pub drops: Rc<Cell<usize>>,
    }

    impl<const N: usize> Drop for PairedMaps<N> {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
        }
    }
}

pub mod renderer {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ExpectedPending {
        pub frame: u64,
        pub id: u64,
        pub generation: u64,
    }
}

use contracts::PairedMaps;
use flight::CompletionTicket;
use renderer::ExpectedPending;

struct Slot(RefCell<Option<PairedMaps<1>>>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Boundary {
    Frame,
    Poll,
    Authenticate,
    Authenticated,
    Unlock(ExpectedPending),
}

#[derive(Default)]
struct Trace {
    boundaries: RefCell<Vec<Boundary>>,
    installed: Cell<bool>,
}

impl Trace {
    fn record(&self, boundary: Boundary) {
        self.boundaries.borrow_mut().push(boundary);
    }
}

struct Renderer<'a> {
    trace: &'a Trace,
    next: u64,
    pending: ExpectedPending,
}

impl Renderer<'_> {
    fn paired_next_frame(&self) -> u64 {
        self.next
    }

    fn paired_pending_ticket<const N: usize>(
        &self,
        _: &Host,
        expected: &ExpectedPending,
        maps: &PairedMaps<N>,
    ) -> Result<CompletionTicket, ViewerError> {
        self.trace.record(Boundary::Authenticate);
        if self.pending != *expected || maps.id != expected.id {
            return Err(ViewerError::Driver("original Pending refused".into()));
        }
        self.trace.record(Boundary::Authenticated);
        Ok(CompletionTicket(43))
    }
}

struct Host;

pub struct Session<'a> {
    trace: &'a Trace,
    host: Host,
    frame: u64,
    unlock: Result<(), ()>,
}

impl Session<'_> {
    pub fn paired_delivery_unlock(&mut self, expected: &ExpectedPending) -> Result<(), ()> {
        self.trace.record(Boundary::Unlock(*expected));
        self.unlock
    }
}

pub struct WindowlessRetained<'a> {
    session: Session<'a>,
    renderer: Renderer<'a>,
    slot: &'a Slot,
    publish: Option<PairedMaps<1>>,
    outcome: Result<bool, ViewerError>,
    exit_during_frame: bool,
    closed: bool,
}

impl WindowlessRetained<'_> {
    fn ensure_open(&self) -> Result<(), ViewerError> {
        if self.closed {
            return Err(ViewerError::Driver("original closed".into()));
        }
        Ok(())
    }

    fn frame(&mut self) -> Result<bool, ViewerError> {
        self.session.trace.record(Boundary::Frame);
        if let Ok(mut slot) = self.slot.0.try_borrow_mut()
            && slot.is_none()
        {
            *slot = self.publish.take();
            self.session.trace.installed.set(slot.is_some());
        }
        self.renderer.next += 1;
        self.session.frame += 1;
        self.closed = self.exit_during_frame;
        std::mem::replace(&mut self.outcome, Ok(false))
    }

    pub fn poll(&mut self) -> Result<bool, ViewerError> {
        self.session.trace.record(Boundary::Poll);
        Ok(false)
    }

    fn is_closed(&self) -> bool {
        self.closed
    }
}
