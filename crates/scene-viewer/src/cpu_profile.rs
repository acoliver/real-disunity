//! Opt-in, bounded CPU wall spans for a live viewer on the calling thread.

use std::{
    cell::RefCell,
    marker::PhantomData,
    rc::Rc,
    time::{Duration, Instant},
};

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

    /// Stream each completed update to `emit`. Its rows are reused on the next update.
    pub fn begin_updates(emit: impl FnMut(UpdateSpans<'_>) + 'static) -> Option<Self> {
        let profile = Self::begin()?;
        ACTIVE.with_borrow_mut(|active| {
            let records = active.as_mut().expect("owned CPU recorder");
            records.limit = 8192;
            records.updates = Some(Updates {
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
