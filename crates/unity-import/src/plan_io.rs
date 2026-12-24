//! Totals for serialized reads, decodes and sidecar writes in one player import.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
pub struct PlanIo(Arc<Mutex<Totals>>);

#[derive(Default)]
struct Totals {
    read: Duration,
    decode: Duration,
    write: Duration,
    busy: Duration,
    class_busy: BTreeMap<String, ClassBusy>,
    /// Peak live decoded bytes ahead of the admitter, set once at the
    /// end of the walk from the pipeline's measurement.
    decode_peak: Option<(u64, BTreeMap<String, u64>, usize)>,
}

#[derive(Default)]
struct ClassBusy {
    count: usize,
    total: Duration,
    max: Duration,
    wait: Duration,
    max_wait: Duration,
}

impl PlanIo {
    pub fn reads(&self) -> Duration {
        lock_totals(&self.0).read
    }
    pub fn decodes(&self) -> Duration {
        lock_totals(&self.0).decode
    }
    pub fn writes(&self) -> Duration {
        lock_totals(&self.0).write
    }
    /// Busy time of the single admitter thread: admission and discovery only,
    /// excluding time spent waiting for a decoded asset.
    pub fn admitter_busy(&self) -> Duration {
        lock_totals(&self.0).busy
    }

    /// Time the admitter spent blocked waiting for a prefetched decode result:
    /// time inside `recv` for a result, summed over every class.
    /// Record the pipeline's peak live decoded bytes: the overall peak,
    /// the per-class peaks, and the peak in-flight count.
    pub(crate) fn decode_peak(
        &self,
        peak_live: u64,
        peak_by_class: BTreeMap<String, u64>,
        peak_in_flight: usize,
    ) {
        let mut totals = lock_totals(&self.0);
        totals.decode_peak = Some((peak_live, peak_by_class, peak_in_flight));
    }

    /// The recorded peak live decoded bytes, when the pipeline reported it.
    pub fn decode_peak_report(&self) -> Option<(u64, BTreeMap<String, u64>, usize)> {
        lock_totals(&self.0).decode_peak.clone()
    }

    pub fn admitter_wait(&self) -> Duration {
        self.0
            .lock()
            .expect("plan io totals")
            .class_busy
            .values()
            .map(|row| row.wait)
            .sum()
    }

    pub(crate) fn read<T>(&self, work: impl FnOnce() -> T) -> T {
        measure(&self.0, |totals| &mut totals.read, work)
    }
    pub(crate) fn decode<T>(&self, work: impl FnOnce() -> T) -> T {
        measure(&self.0, |totals| &mut totals.decode, work)
    }
    pub(crate) fn write<T>(&self, work: impl FnOnce() -> T) -> T {
        measure(&self.0, |totals| &mut totals.write, work)
    }
    /// The per-class admitter busy split, sorted by own-work total descending:
    /// each row is `(class, count, own-work total ms, own-work max ms, wait
    /// total ms, wait max ms)`. Own work is time inside the class's admission
    /// and discovery; wait is time blocked in `recv` for a prefetched result,
    /// measured on a separate span so the two never double-count.
    pub fn class_busy(&self) -> Vec<(String, usize, f64, f64, f64, f64)> {
        let totals = lock_totals(&self.0);
        let mut rows: Vec<_> = totals
            .class_busy
            .iter()
            .map(|(class, row)| {
                (
                    class.clone(),
                    row.count,
                    row.total.as_secs_f64() * 1000.0,
                    row.max.as_secs_f64() * 1000.0,
                    row.wait.as_secs_f64() * 1000.0,
                    row.max_wait.as_secs_f64() * 1000.0,
                )
            })
            .collect();
        rows.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        rows
    }

    /// Record one blocked span for `class`: time spent in `recv`, a lock or a
    /// condvar waiting for a prefetched result. Wait never enters the busy
    /// total, so own-work and wait stay separate.
    pub(crate) fn class_wait(&self, class: &str, elapsed: Duration) {
        let mut totals = lock_totals(&self.0);
        let row = totals.class_busy.entry(class.to_owned()).or_default();
        row.wait += elapsed;
        if elapsed > row.max_wait {
            row.max_wait = elapsed;
        }
    }
    /// Like `class_busy_measure` but does not add to the busy total: for a
    /// sub-span of a step already measured by the enclosing `admit`.
    pub(crate) fn class_only_measure<T>(&self, class: &str, work: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let result = work();
        let elapsed = start.elapsed();
        let mut totals = lock_totals(&self.0);
        let row = totals.class_busy.entry(class.to_owned()).or_default();
        row.count += 1;
        row.total += elapsed;
        if elapsed > row.max {
            row.max = elapsed;
        }
        result
    }
    pub(crate) fn class_busy_measure<T>(&self, class: &str, work: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let result = work();
        let elapsed = start.elapsed();
        let mut totals = lock_totals(&self.0);
        totals.busy += elapsed;
        let row = totals.class_busy.entry(class.to_owned()).or_default();
        row.count += 1;
        row.total += elapsed;
        if elapsed > row.max {
            row.max = elapsed;
        }
        result
    }
}

fn lock_totals(totals: &Mutex<Totals>) -> std::sync::MutexGuard<'_, Totals> {
    // A panic can interrupt only one timing update; partial report totals are harmless.
    totals
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn measure<T>(
    totals: &Mutex<Totals>,
    pick: impl FnOnce(&mut Totals) -> &mut Duration,
    work: impl FnOnce() -> T,
) -> T {
    let start = Instant::now();
    let result = work();
    let mut guard = lock_totals(totals);
    *pick(&mut guard) += start.elapsed();
    result
}
