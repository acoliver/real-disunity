//! Test evidence from the live authored loop and externally scheduled native work.

use std::cell::{Cell, RefCell};
use worldrunner_render_gpu::{flight::CompletionTicket, submission::Publications};

use crate::{DrawContext, PassEntry, contracts::RasterId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recording {
    Entry(PassEntry),
    ExternalOperation(RasterId),
    Draw {
        workload: RasterId,
        entry: Option<PassEntry>,
    },
}

#[derive(Debug)]
pub struct Record {
    pub frame: Publications,
    pub recording: Recording,
}

#[derive(Debug)]
pub struct ComposedCapture {
    pub frame: Publications,
    pub serial: u64,
    pub ticket: CompletionTicket,
}

#[derive(Debug, Default)]
pub struct Observation {
    pub recordings: Vec<Record>,
    pub captures: Vec<ComposedCapture>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Observation>> = const { RefCell::new(None) };
    static EXTERNAL: Cell<bool> = const { Cell::new(false) };
}

pub fn observe(run: impl FnOnce()) -> Observation {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            ACTIVE.take();
        }
    }
    assert!(ACTIVE.replace(Some(Observation::default())).is_none());
    let _reset = Reset;
    run();
    ACTIVE.take().expect("active observation")
}

pub fn observing() -> bool {
    ACTIVE.with_borrow(Option::is_some)
}

pub fn composed_capture(capture: ComposedCapture) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(active) = active {
            active.captures.push(capture);
        }
    });
}

pub(crate) fn external<T>(run: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            EXTERNAL.set(self.0);
        }
    }
    let _reset = Reset(EXTERNAL.replace(true));
    run()
}

pub(crate) fn operation(id: RasterId) {
    if EXTERNAL.get() {
        record(Recording::ExternalOperation(id));
    }
}

pub(crate) fn draw(workload: RasterId, context: Option<&DrawContext>) {
    record(Recording::Draw {
        workload,
        entry: context.map(|context| context.entry),
    });
}

pub(crate) fn record(recording: Recording) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(active) = active
            && let Some(frame) = Publications::current()
        {
            active.recordings.push(Record { frame, recording });
        }
    });
}
