//! Opt-in, bounded CPU wall spans for a live viewer on the calling thread.

use std::{
    cell::RefCell,
    marker::PhantomData,
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use worldrunner_render_gpu::flight::{CompletionTicket, FrameAdmission as Flight};
use worldrunner_render_post::contracts::encode_times;

thread_local! {
    static ACTIVE: RefCell<Option<Records>> = const { RefCell::new(None) };
}

struct Records {
    rows: Vec<CpuSpan>,
    limit: usize,
    frame: u64,
    dropped: u64,
    covered: Duration,
    updates: Option<Updates>,
    /// Where a worker thread's rows go instead of `rows`.
    sink: Option<SharedSink>,
    /// Merged rows for updates that have not started, released by `start_update`.
    ahead: Vec<CpuSpan>,
}

struct Updates {
    budget_flight: Option<Flight>,
    emit: Box<dyn FnMut(UpdateSpans<'_>)>,
    start: Option<Instant>,
    previous: Option<Instant>,
    gap: Option<Duration>,
}

/// Measurements between successive submissions, beginning at window-loop startup.
pub struct UpdateSpans<'a> {
    pub frame: u64,
    pub elapsed: Duration,
    pub total: Duration,
    pub gap: Duration,
    pub rows: &'a [CpuSpan],
    pub dropped: u64,
}

/// One CPU wall measurement. Nested spans overlap and must not be summed.
#[derive(Debug)]
pub struct CpuSpan {
    /// Player update identity, or zero during renderer initialization.
    pub frame: u64,
    /// Stable measured boundary.
    pub stage: &'static str,
    /// Monotonic CPU wall duration, including waits inside the boundary.
    pub duration: Duration,
    /// Wall duration excluding nested spans on this thread.
    pub exclusive: Duration,
    /// Optional counts or actual adapter identity.
    pub detail: Option<String>,
}

/// Owns a recorder on this thread. Dropping it discards uncollected records.
pub struct CpuProfile(PhantomData<Rc<()>>);

impl CpuProfile {
    /// Start collecting at most 4096 rows. Nested profiling is rejected.
    pub fn begin() -> Option<Self> {
        let profile = ACTIVE.with_borrow_mut(|active| {
            if active.is_some() {
                return None;
            }
            *active = Some(Records {
                rows: Vec::new(),
                limit: 4096,
                frame: 0,
                dropped: 0,
                covered: Duration::ZERO,
                updates: None,
                sink: None,
                ahead: Vec::new(),
            });
            Some(Self(PhantomData))
        })?;
        encode_times::set_enabled(true);
        Some(profile)
    }

    /// Opens a recorder for one update, with a fresh row budget.
    pub fn frame_profile(frame: u64) -> Option<Self> {
        let profile = Self::begin()?;
        Self::frame(frame);
        Some(profile)
    }

    /// Whether this thread is currently recording.
    pub fn enabled() -> bool {
        ACTIVE.with_borrow(Option::is_some)
    }

    /// The update this thread's spans are recorded for, when it records.
    pub fn current_frame() -> Option<u64> {
        ACTIVE.with_borrow(|active| active.as_ref().map(|records| records.frame))
    }

    pub(crate) fn tracking_updates() -> bool {
        ACTIVE.with_borrow(|active| {
            active
                .as_ref()
                .is_some_and(|records| records.updates.is_some())
        })
    }

    /// A held capture can run a viewer tick without starting a game update.
    pub(crate) fn prior_submission(completed: Option<bool>) {
        let advancing = ACTIVE.with_borrow(|active| {
            active
                .as_ref()
                .and_then(|records| records.updates.as_ref())
                .is_some_and(|updates| updates.gap.is_some())
        });
        if advancing {
            let status = match completed {
                None => "none_pending",
                Some(true) => "completed_during_tick",
                Some(false) => "still_pending",
            };
            Self::detail("prior_submission", || format!("prior_submission={status}"));
        }
    }

    /// Observe tick entry separately from the first budget recovery during this tick.
    pub fn with_tick<T>(flight: &Flight, tick: impl FnOnce() -> T) -> T {
        if !Self::tracking_updates() {
            return tick();
        }
        let prior = flight.oldest_incomplete();
        ACTIVE.with_borrow_mut(|active| {
            if let Some(updates) = active.as_mut().and_then(|records| records.updates.as_mut()) {
                updates.budget_flight = Some(flight.clone());
            }
        });
        let result = tick();
        ACTIVE.with_borrow_mut(|active| {
            if let Some(updates) = active.as_mut().and_then(|records| records.updates.as_mut()) {
                updates.budget_flight = None;
            }
        });
        Self::prior_submission(prior.map(|ticket| ticket.is_complete()));
        result
    }

    /// Take the tick's one recovery sample. Even an empty queue consumes the sample,
    /// so later builds and diagnostic probes cannot change its meaning.
    pub fn budget_recovery() -> Option<BudgetRecovery> {
        let flight = ACTIVE.with_borrow_mut(|active| {
            let updates = active.as_mut()?.updates.as_mut()?;
            updates.gap?;
            updates.budget_flight.take()
        })?;
        Some(BudgetRecovery {
            ticket: flight.oldest_incomplete(),
            thread: PhantomData,
        })
    }

    /// Stream each completed update to `emit`. Its rows are reused on the next update.
    pub fn begin_updates(emit: impl FnMut(UpdateSpans<'_>) + 'static) -> Option<Self> {
        let profile = Self::begin()?;
        ACTIVE.with_borrow_mut(|active| {
            let records = active.as_mut().expect("owned CPU recorder");
            records.limit = 8192;
            records.updates = Some(Updates {
                budget_flight: None,
                emit: Box::new(emit),
                start: None,
                previous: None,
                gap: None,
            });
        });
        Some(profile)
    }

    /// Establish the time origin just before entering the window loop.
    pub fn start_updates() {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(records) = active.as_mut()
                && let Some(updates) = &mut records.updates
            {
                let now = Instant::now();
                updates.start = Some(now);
                updates.previous = Some(now);
                records.clear_rows();
                records.ahead.clear();
            }
        });
    }

    /// Mark the start of a game update, excluding redraws that hold the game for capture.
    pub fn start_update(frame: u64) {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(records) = active.as_mut()
                && let Some(updates) = &mut records.updates
                && let Some(previous) = updates.previous
            {
                records.frame = frame;
                updates.gap = Some(previous.elapsed());
                records.release_ahead(frame);
            }
        });
    }

    /// Deliver and clear the active update after its submission.
    pub fn complete_update() {
        ACTIVE.with_borrow_mut(|active| {
            let Some(records) = active.as_mut() else {
                return;
            };
            let Some(updates) = &mut records.updates else {
                return;
            };
            let (Some(start), Some(previous), Some(gap)) =
                (updates.start, updates.previous, updates.gap.take())
            else {
                return;
            };
            let now = Instant::now();
            (updates.emit)(UpdateSpans {
                frame: records.frame,
                elapsed: now - start,
                total: now - previous,
                gap,
                rows: &records.rows,
                dropped: records.dropped,
            });
            updates.previous = Some(now);
            records.clear_rows();
        });
    }

    /// Abandon the active update without delivering it, clearing rows and gap.
    /// Used when a settings update is refused and no frame was submitted.
    pub(crate) fn abandon_update() {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(records) = active.as_mut()
                && let Some(updates) = &mut records.updates
                && updates.gap.take().is_some()
            {
                records.clear_rows();
            }
        });
    }

    /// Correlate subsequent spans with the supplied update identity.
    pub fn frame(frame: u64) {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(records) = active {
                records.frame = frame;
                if let Some(sink) = &records.sink {
                    locked(sink).frame = frame;
                }
            }
        });
    }

    /// Start a CPU span; inactive profiling does not read the clock.
    pub fn span(stage: &'static str) -> Span {
        let start = ACTIVE.with_borrow(|active| {
            active
                .as_ref()
                .map(|records| (Instant::now(), records.frame, records.covered))
        });
        Span {
            stage,
            start,
            thread: PhantomData,
        }
    }

    /// Add untimed metadata only when recording is active.
    pub fn detail(stage: &'static str, detail: impl FnOnce() -> String) {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(records) = active {
                records.push(CpuSpan {
                    frame: records.frame,
                    stage,
                    duration: Duration::ZERO,
                    exclusive: Duration::ZERO,
                    detail: Some(detail()),
                });
            }
        });
    }

    /// Reports this thread's encode counts as one `encode_counters` detail row, taking them so
    /// each count is reported exactly once. Call once per frame on every thread that admits and
    /// encodes, so a windowed run carries the render thread's counts as well as the main thread's:
    /// rows from the render thread land in the update that is current when main merges them,
    /// because production never tags the render thread's frame. Only taken while the profile
    /// records, so the counts keep accruing for the next report when it is off.
    pub fn encode_counters() {
        Self::detail("encode_counters", || {
            let stats = worldrunner_render_post::contracts::take_encode_stats();
            let times = encode_times::take();
            format!(
                concat!(
                    "operations_validated={} operations_reused={} draws_validated={} ",
                    "draws_fresh_checked={} draws_packet_reused={} draws_recorded={} ",
                    "bundles_built={} bundles_executed={} passes_begun={} ",
                    "passes_joinable={} passes_split_by_work={} ",
                    "draw_ops_fresh={} draw_ops_unremembered={} draw_ops_changed={} ",
                    "encode_inputs_ns={} encode_admit_ns={} encode_prepare_ns={} ",
                    "encode_record_ns={} encode_finish_ns={} encode_pass_begin_ns={} ",
                    "encode_pass_draws_ns={} encode_pass_end_ns={}"
                ),
                stats.operations_validated,
                stats.operations_reused,
                stats.draws_validated,
                stats.draws_fresh_checked,
                stats.draws_packet_reused,
                stats.draws_recorded,
                stats.bundles_built,
                stats.bundles_executed,
                stats.passes_begun,
                stats.passes_joinable,
                stats.passes_split_by_work,
                stats.draw_ops_fresh,
                stats.draw_ops_unremembered,
                stats.draw_ops_changed,
                times.inputs,
                times.admit,
                times.prepare,
                times.record,
                times.finish,
                times.pass_begin,
                times.pass_draws,
                times.pass_end,
            )
        });
    }

    /// Stop collection and return retained rows and the count omitted at the bound.
    pub fn finish(self) -> (Vec<CpuSpan>, u64) {
        let result = ACTIVE.with_borrow_mut(|active| {
            let records = active.take().expect("owned CPU recorder");
            (records.rows, records.dropped)
        });
        encode_times::set_enabled(false);
        result
    }
}

/// Rows a worker thread recorded, shared between its recorder and the collector's owner.
struct Sink {
    rows: Vec<CpuSpan>,
    dropped: u64,
    frame: u64,
}

const WORKER_LIMIT: usize = 4096;

type SharedSink = Arc<Mutex<Sink>>;

fn locked(sink: &SharedSink) -> MutexGuard<'_, Sink> {
    sink.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Collects spans recorded on another thread. It is `Send` so the worker can own it, and
/// `take` hands its rows to the profile thread for `CpuProfile::merge`.
pub struct WorkerSpans(SharedSink);

/// Spans a worker recorded, ready to merge into the profile thread's update. Each row keeps the
/// frame it was recorded for; `frame` is the worker's frame when the batch was taken.
#[derive(Debug)]
pub struct SpanBatch {
    pub frame: u64,
    pub rows: Vec<CpuSpan>,
    /// Rows the worker's own bound refused.
    pub dropped: u64,
}

/// Records on the installing thread until dropped.
pub struct WorkerRecorder(PhantomData<Rc<()>>);

impl CpuProfile {
    /// A collector a worker thread installs to record its spans.
    pub fn worker() -> WorkerSpans {
        WorkerSpans(Arc::new(Mutex::new(Sink {
            rows: Vec::new(),
            dropped: 0,
            frame: 0,
        })))
    }

    /// Add a worker's spans to the update their rows name, counting them against this
    /// recorder's row bound. Rows for an update that has not started wait for it; rows for an
    /// update already emitted go out with the next line under their own frame.
    pub fn merge(batch: SpanBatch) {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(records) = active {
                records.merge(batch);
            }
        });
    }

    /// As [`Self::merge`], for spans of work this thread waited for: their time counts as covered,
    /// so a span open here keeps only its own.
    pub fn merge_waited(batch: SpanBatch) {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(records) = active {
                records.covered += batch.rows.iter().map(|row| row.exclusive).sum::<Duration>();
                records.merge(batch);
            }
        });
    }
}

impl WorkerSpans {
    /// Record this thread's spans into the collector. A thread that already records its own
    /// profile cannot also host a worker.
    pub fn install(&self) -> Option<WorkerRecorder> {
        let recorder = ACTIVE.with_borrow_mut(|active| {
            if active.is_some() {
                return None;
            }
            let frame = locked(&self.0).frame;
            *active = Some(Records {
                rows: Vec::new(),
                limit: WORKER_LIMIT,
                frame,
                dropped: 0,
                covered: Duration::ZERO,
                updates: None,
                sink: Some(Arc::clone(&self.0)),
                ahead: Vec::new(),
            });
            Some(WorkerRecorder(PhantomData))
        })?;
        encode_times::set_enabled(true);
        Some(recorder)
    }

    /// Hand over the spans recorded so far, leaving the collector empty.
    pub fn take(&self) -> SpanBatch {
        let mut sink = locked(&self.0);
        SpanBatch {
            frame: sink.frame,
            rows: std::mem::take(&mut sink.rows),
            dropped: std::mem::take(&mut sink.dropped),
        }
    }
}

impl Drop for WorkerRecorder {
    fn drop(&mut self) {
        drop(ACTIVE.with_borrow_mut(Option::take));
        encode_times::set_enabled(false);
    }
}

impl Drop for CpuProfile {
    fn drop(&mut self) {
        drop(ACTIVE.with_borrow_mut(Option::take));
        encode_times::set_enabled(false);
    }
}

impl Records {
    fn clear_rows(&mut self) {
        self.rows.clear();
        self.dropped = 0;
        self.covered = Duration::ZERO;
    }

    fn push(&mut self, row: CpuSpan) {
        if let Some(sink) = &self.sink {
            let mut sink = locked(sink);
            if sink.rows.len() < self.limit {
                sink.rows.push(row);
            } else {
                sink.dropped = sink.dropped.saturating_add(1);
            }
        } else if self.has_room() {
            self.rows.push(row);
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }

    fn merge(&mut self, batch: SpanBatch) {
        self.dropped = self.dropped.saturating_add(batch.dropped);
        for row in batch.rows {
            if self.updates.is_some() && row.frame > self.frame && self.has_room() {
                self.ahead.push(row);
            } else {
                self.push(row);
            }
        }
    }

    fn has_room(&self) -> bool {
        self.rows.len() + self.ahead.len() < self.limit
    }

    /// Move merged rows for updates up to `frame` into the update that just started.
    fn release_ahead(&mut self, frame: u64) {
        let (ready, later) = std::mem::take(&mut self.ahead)
            .into_iter()
            .partition(|row| row.frame <= frame);
        self.ahead = later;
        self.rows.extend(ready);
    }
}

/// Records the selected ticket on every recovery exit, including errors.
#[must_use]
pub struct BudgetRecovery {
    ticket: Option<CompletionTicket>,
    thread: PhantomData<Rc<()>>,
}

impl Drop for BudgetRecovery {
    fn drop(&mut self) {
        let status = match &self.ticket {
            Some(ticket) if ticket.is_complete() => "completed_during_recovery",
            Some(_) => "still_pending",
            None => "none_pending",
        };
        CpuProfile::detail("budget_submission", || {
            format!("budget_submission={status}")
        });
    }
}

/// Records the measured boundary on drop, including error exits.
pub struct Span {
    stage: &'static str,
    start: Option<(Instant, u64, Duration)>,
    thread: PhantomData<Rc<()>>,
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some((start, frame, covered)) = self.start {
            let duration = start.elapsed();
            ACTIVE.with_borrow_mut(|active| {
                if let Some(records) = active {
                    let exclusive =
                        duration.saturating_sub(records.covered.saturating_sub(covered));
                    records.covered += exclusive;
                    records.push(CpuSpan {
                        frame,
                        stage: self.stage,
                        duration,
                        exclusive,
                        detail: None,
                    });
                }
            });
        }
    }
}

#[cfg(test)]
#[path = "cpu_profile_timing_tests.rs"]
mod timing_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const fn assert_send<T: Send>() {}
    const _: () = {
        assert_send::<WorkerSpans>();
        assert_send::<SpanBatch>();
    };

    type Lines = Rc<RefCell<Vec<(u64, Vec<(u64, &'static str, Duration, Duration)>, u64)>>>;

    fn collect_lines() -> (Lines, CpuProfile) {
        let lines = Lines::default();
        let sink = Rc::clone(&lines);
        let profile = CpuProfile::begin_updates(move |update| {
            let rows = update
                .rows
                .iter()
                .map(|row| (row.frame, row.stage, row.duration, row.exclusive))
                .collect();
            sink.borrow_mut().push((update.frame, rows, update.dropped));
        })
        .unwrap();
        CpuProfile::start_updates();
        (lines, profile)
    }

    fn record_on_worker(frame: u64, work: impl FnOnce() + Send + 'static) -> SpanBatch {
        let spans = CpuProfile::worker();
        std::thread::spawn(move || {
            let recorder = spans.install().expect("worker thread is not profiling");
            CpuProfile::frame(frame);
            work();
            drop(recorder);
            spans
        })
        .join()
        .unwrap()
        .take()
    }

    fn sleep_span(stage: &'static str, ms: u64) {
        let _span = CpuProfile::span(stage);
        std::thread::sleep(Duration::from_millis(ms));
    }

    #[test]
    fn worker_spans_merge_into_the_next_update_line() {
        let (lines, profile) = collect_lines();
        CpuProfile::start_update(5);
        sleep_span("host_advance", 1);
        let batch = record_on_worker(5, || sleep_span("viewer_submit", 4));
        assert_eq!(batch.frame, 5);
        CpuProfile::merge(batch);
        CpuProfile::complete_update();
        drop(profile);
        let lines = lines.borrow();
        assert_eq!(lines.len(), 1);
        let (frame, rows, dropped) = &lines[0];
        assert_eq!((*frame, *dropped), (5, 0));
        let submit = rows.iter().find(|row| row.1 == "viewer_submit").unwrap();
        assert_eq!(submit.0, 5);
        assert!(submit.2 >= Duration::from_millis(4));
        assert_eq!(submit.2, submit.3);
        assert!(rows.iter().any(|row| row.1 == "host_advance"));
    }

    #[test]
    fn exclusive_time_stays_within_each_thread() {
        let (lines, profile) = collect_lines();
        CpuProfile::start_update(1);
        {
            let _outer = CpuProfile::span("viewer_render");
            let batch = record_on_worker(1, || {
                let _parent = CpuProfile::span("viewer_scene_encode");
                std::thread::sleep(Duration::from_millis(2));
                sleep_span("viewer_submit", 3);
            });
            CpuProfile::merge(batch);
        }
        CpuProfile::complete_update();
        drop(profile);
        let lines = lines.borrow();
        let rows = &lines[0].1;
        let row = |stage| rows.iter().find(|row| row.1 == stage).unwrap();
        let (outer, parent, child) = (
            row("viewer_render"),
            row("viewer_scene_encode"),
            row("viewer_submit"),
        );
        assert_eq!(
            outer.2, outer.3,
            "a worker span must not reduce this thread's span"
        );
        assert_eq!(child.2, child.3);
        assert_eq!(parent.3 + child.3, parent.2);
        assert!(parent.3 >= Duration::from_millis(2));
    }

    #[test]
    fn a_late_batch_lands_in_the_next_line_under_its_own_frame() {
        let (lines, profile) = collect_lines();
        CpuProfile::start_update(1);
        CpuProfile::complete_update();
        CpuProfile::start_update(2);
        CpuProfile::merge(record_on_worker(1, || sleep_span("viewer_submit", 1)));
        CpuProfile::merge(record_on_worker(3, || sleep_span("viewer_finish", 1)));
        CpuProfile::complete_update();
        CpuProfile::start_update(3);
        CpuProfile::complete_update();
        drop(profile);
        let lines = lines.borrow();
        let stages = |line: usize| {
            lines[line]
                .1
                .iter()
                .map(|row| (row.0, row.1))
                .collect::<Vec<_>>()
        };
        assert!(stages(0).is_empty());
        assert_eq!(stages(1), [(1, "viewer_submit")]);
        assert_eq!(stages(2), [(3, "viewer_finish")]);
    }

    #[test]
    fn a_span_around_waited_worker_spans_keeps_only_its_own_time() {
        let profile = CpuProfile::begin().unwrap();
        {
            let _wait = CpuProfile::span("build_wait");
            CpuProfile::merge_waited(record_on_worker(0, || sleep_span("build", 5)));
        }
        let (rows, _) = profile.finish();
        let row = |stage| rows.iter().find(|row| row.stage == stage).unwrap();
        let (wait, build) = (row("build_wait"), row("build"));
        assert_eq!(
            wait.exclusive,
            wait.duration.saturating_sub(build.exclusive)
        );
    }

    #[test]
    fn merged_batches_count_against_the_limit() {
        let profile = CpuProfile::begin().unwrap();
        for _ in 0..4090 {
            CpuProfile::detail("filler", String::new);
        }
        CpuProfile::merge(record_on_worker(0, || {
            for _ in 0..10 {
                drop(CpuProfile::span("worker"));
            }
        }));
        let (rows, dropped) = profile.finish();
        assert_eq!((rows.len(), dropped), (4096, 4));

        let profile = CpuProfile::begin().unwrap();
        let batch = record_on_worker(0, || {
            for _ in 0..4100 {
                drop(CpuProfile::span("worker"));
            }
        });
        assert_eq!((batch.rows.len(), batch.dropped), (4096, 4));
        CpuProfile::merge(batch);
        let (rows, dropped) = profile.finish();
        assert_eq!((rows.len(), dropped), (4096, 4));
    }

    #[test]
    fn a_taken_batch_is_not_delivered_twice() {
        let spans = CpuProfile::worker();
        let spans = std::thread::spawn(move || {
            let recorder = spans.install().unwrap();
            drop(CpuProfile::span("once"));
            drop(recorder);
            spans
        })
        .join()
        .unwrap();
        assert_eq!(spans.take().rows.len(), 1);
        assert!(spans.take().rows.is_empty());
    }

    #[test]
    fn only_advancing_ticks_report_their_own_prior_submission() {
        assert!(!CpuProfile::tracking_updates());
        let profile = CpuProfile::begin_updates(|update| {
            let expected = match update.frame {
                1 => "prior_submission=none_pending",
                2 => "prior_submission=completed_during_tick",
                3 => "prior_submission=still_pending",
                _ => unreachable!(),
            };
            assert_eq!(update.rows.len(), 1);
            assert_eq!(update.rows[0].detail.as_deref(), Some(expected));
            assert_eq!(update.rows[0].duration, Duration::ZERO);
        })
        .unwrap();
        CpuProfile::start_updates();
        assert!(CpuProfile::tracking_updates());
        for (frame, status) in [(1, None), (2, Some(true)), (3, Some(false))] {
            CpuProfile::prior_submission(Some(false));
            CpuProfile::start_update(frame);
            CpuProfile::prior_submission(status);
            CpuProfile::complete_update();
        }
        drop(profile);
    }

    #[test]
    fn the_encode_counters_report_carries_each_count_once_and_resets() {
        use worldrunner_render_post::contracts::{
            EncodeStats, encode_stats::seed as seed_encode_stats, take_encode_stats,
        };
        take_encode_stats();
        let profile = CpuProfile::begin().unwrap();
        seed_encode_stats(EncodeStats {
            operations_validated: 1,
            operations_reused: 2,
            draws_validated: 3,
            draws_fresh_checked: 4,
            draws_packet_reused: 5,
            draws_recorded: 6,
            bundles_built: 7,
            bundles_executed: 8,
            passes_begun: 9,
            passes_joinable: 13,
            passes_split_by_work: 14,
            draw_ops_fresh: 10,
            draw_ops_unremembered: 11,
            draw_ops_changed: 12,
        });
        CpuProfile::encode_counters();
        CpuProfile::encode_counters();
        let (rows, dropped) = profile.finish();
        assert_eq!(dropped, 0);
        let groups: Vec<_> = rows
            .iter()
            .filter(|row| row.stage == "encode_counters")
            .collect();
        assert_eq!(groups.len(), 2);
        assert_eq!(
            groups[0].detail.as_deref(),
            Some(concat!(
                "operations_validated=1 operations_reused=2 draws_validated=3 ",
                "draws_fresh_checked=4 draws_packet_reused=5 draws_recorded=6 ",
                "bundles_built=7 bundles_executed=8 passes_begun=9 ",
                "passes_joinable=13 passes_split_by_work=14 ",
                "draw_ops_fresh=10 draw_ops_unremembered=11 draw_ops_changed=12 ",
                "encode_inputs_ns=0 encode_admit_ns=0 encode_prepare_ns=0 ",
                "encode_record_ns=0 encode_finish_ns=0 encode_pass_begin_ns=0 ",
                "encode_pass_draws_ns=0 encode_pass_end_ns=0"
            ))
        );
        assert_eq!(
            groups[1].detail.as_deref(),
            Some(concat!(
                "operations_validated=0 operations_reused=0 draws_validated=0 ",
                "draws_fresh_checked=0 draws_packet_reused=0 draws_recorded=0 ",
                "bundles_built=0 bundles_executed=0 passes_begun=0 ",
                "passes_joinable=0 passes_split_by_work=0 ",
                "draw_ops_fresh=0 draw_ops_unremembered=0 draw_ops_changed=0 ",
                "encode_inputs_ns=0 encode_admit_ns=0 encode_prepare_ns=0 ",
                "encode_record_ns=0 encode_finish_ns=0 encode_pass_begin_ns=0 ",
                "encode_pass_draws_ns=0 encode_pass_end_ns=0"
            ))
        );
    }

    #[test]
    fn spans_are_opt_in_correlated_and_bounded() {
        drop(CpuProfile::span("inactive"));
        let profile = CpuProfile::begin().unwrap();
        assert!(CpuProfile::begin().is_none());
        CpuProfile::frame(7);
        {
            let _span = CpuProfile::span("native_advance");
        }
        CpuProfile::detail("adapter", || "selected adapter".into());
        for _ in 0..4096 {
            drop(CpuProfile::span("overflow"));
        }
        let (rows, dropped) = profile.finish();
        assert_eq!(rows.len(), 4096);
        assert_eq!(dropped, 2);
        assert_eq!(rows[0].frame, 7);
        assert_eq!(rows[0].stage, "native_advance");
        assert!(
            rows[0]
                .duration
                .as_nanos()
                .to_string()
                .parse::<u128>()
                .is_ok()
        );
        assert_eq!(rows[1].detail.as_deref(), Some("selected adapter"));
        assert!(CpuProfile::begin().is_some());
    }
}
