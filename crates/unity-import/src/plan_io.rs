//! Totals for serialized reads, decodes and sidecar writes in one player import.
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
pub struct PlanIo(Rc<Totals>);

#[derive(Default)]
struct Totals {
    read: Cell<Duration>,
    decode: Cell<Duration>,
    write: Cell<Duration>,
}

impl PlanIo {
    pub fn reads(&self) -> Duration {
        self.0.read.get()
    }
    pub fn decodes(&self) -> Duration {
        self.0.decode.get()
    }
    pub fn writes(&self) -> Duration {
        self.0.write.get()
    }

    pub(crate) fn read<T>(&self, work: impl FnOnce() -> T) -> T {
        measure(&self.0.read, work)
    }
    pub(crate) fn decode<T>(&self, work: impl FnOnce() -> T) -> T {
        measure(&self.0.decode, work)
    }
    pub(crate) fn write<T>(&self, work: impl FnOnce() -> T) -> T {
        measure(&self.0.write, work)
    }
}

fn measure<T>(total: &Cell<Duration>, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = work();
    total.set(total.get() + start.elapsed());
    result
}
