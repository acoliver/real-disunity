//! Opt-in, bounded CPU wall spans for a live viewer on the calling thread.

use std::{
    cell::RefCell,
    marker::PhantomData,
    rc::Rc,
    time::{Duration, Instant},
};

use worldrunner_render_gpu::flight::{CompletionTicket, FrameAdmission as Flight};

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
        ACTIVE.with_borrow_mut(|active| {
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
            });
            Some(Self(PhantomData))
        })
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

    /// Adds rows another thread recorded of work this thread waited for, as this thread's
    /// current frame. Their time counts as covered, so a span open here keeps only its own.
    pub fn absorb(rows: Vec<CpuSpan>, dropped: u64) {
        ACTIVE.with_borrow_mut(|active| {
            if let Some(records) = active {
                for mut row in rows {
                    records.covered += row.exclusive;
                    row.frame = records.frame;
                    records.push(row);
                }
                records.dropped = records.dropped.saturating_add(dropped);
            }
        });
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

    /// Stop collection and return retained rows and the count omitted at the bound.
    pub fn finish(self) -> (Vec<CpuSpan>, u64) {
        ACTIVE.with_borrow_mut(|active| {
            let records = active.take().expect("owned CPU recorder");
            (records.rows, records.dropped)
        })
    }
}

impl Drop for CpuProfile {
    fn drop(&mut self) {
        drop(ACTIVE.with_borrow_mut(Option::take));
    }
}

impl Records {
    fn clear_rows(&mut self) {
        self.rows.clear();
        self.dropped = 0;
        self.covered = Duration::ZERO;
    }

    fn push(&mut self, row: CpuSpan) {
        if self.rows.len() < self.limit {
            self.rows.push(row);
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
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
mod tests {
    use super::*;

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
