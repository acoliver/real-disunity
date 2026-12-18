//! The budget line a run prints while it loads. A harness that stops Play at a deadline never
//! reaches the end-of-run report, so a slow load showed nothing of where the budget went.

use std::time::{Duration, Instant};

use super::GpuWorkReport;
use crate::offscreen::Reclaimed;

/// The flushes between two budget lines.
pub(super) const EVERY_FLUSHES: u64 = 25;

/// The wall time between two budget lines when fewer flushes than that ran.
pub(super) const EVERY: Duration = Duration::from_secs(10);

/// When the last budget line was printed, so the next is due after `EVERY_FLUSHES` flushes or
/// `EVERY` of wall time, whichever comes first.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct BudgetCadence {
    last_flushes: u64,
    last_at: Option<Instant>,
}

impl BudgetCadence {
    /// Whether a line is due after `flushes` flushes in all, at `now`. Answering yes starts the
    /// next interval. The first flush starts the clock.
    pub(super) fn due(&mut self, flushes: u64, now: Instant) -> bool {
        let Some(last_at) = self.last_at else {
            self.last_at = Some(now);
            return false;
        };
        let due = flushes.saturating_sub(self.last_flushes) >= EVERY_FLUSHES
            || now.saturating_duration_since(last_at) >= EVERY;
        if due {
            self.last_flushes = flushes;
            self.last_at = Some(now);
        }
        due
    }
}

/// The figures of one budget line.
pub(super) struct BudgetFigures<'a> {
    pub flush: u64,
    pub budget: u64,
    pub viewer: u64,
    pub play: u64,
    pub reclaimed: &'a Reclaimed,
}

impl BudgetFigures<'_> {
    /// The line, without the `[gpu] ` prefix, with the running totals of the run.
    pub(super) fn line(&self) -> String {
        let given = self.reclaimed;
        format!(
            "budget at flush {}: budget {} bytes, viewer held {} bytes, Play held {} bytes, \
             given back {} bytes ({} textures, {} render textures, {} meshes), uploaded again \
             {} bytes ({} textures, {} meshes), reclaims that waited {}",
            self.flush,
            self.budget,
            self.viewer,
            self.play,
            given.bytes,
            given.textures,
            given.targets,
            given.meshes,
            given.reuploaded_bytes,
            given.reuploaded_textures,
            given.reuploaded_meshes,
            given.waits
        )
    }
}

impl GpuWorkReport {
    /// The budget line when one is due after the flushes so far, at `now`: the budget the run was
    /// last left with, `viewer` bytes the viewer holds, `play` bytes the runtime holds, and what
    /// was given back and uploaded again. `None` while the interval since the last line has not
    /// passed.
    pub(crate) fn budget_progress(
        &mut self,
        viewer: u64,
        play: u64,
        now: Instant,
    ) -> Option<String> {
        if !self.budget_cadence.due(self.flushes, now) {
            return None;
        }
        Some(
            BudgetFigures {
                flush: self.flushes,
                budget: self.storage_budget,
                viewer,
                play,
                reclaimed: &self.reclaimed,
            }
            .line(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_due_after_twenty_five_flushes_and_not_before() {
        let start = Instant::now();
        let mut cadence = BudgetCadence::default();
        assert!(!cadence.due(1, start));
        assert!(!cadence.due(24, start));
        assert!(cadence.due(25, start));
        assert!(!cadence.due(49, start), "24 flushes since the last line");
        assert!(cadence.due(50, start));
    }

    #[test]
    fn a_line_is_due_after_ten_seconds_with_few_flushes() {
        let start = Instant::now();
        let mut cadence = BudgetCadence::default();
        assert!(!cadence.due(1, start));
        assert!(!cadence.due(2, start + Duration::from_millis(9_999)));
        assert!(cadence.due(3, start + EVERY));
        assert!(
            !cadence.due(4, start + EVERY + Duration::from_secs(9)),
            "the interval restarts at the line"
        );
        assert!(cadence.due(5, start + EVERY * 2));
    }

    #[test]
    fn the_line_gives_the_running_totals() {
        let reclaimed = Reclaimed {
            textures: 3,
            meshes: 2,
            targets: 1,
            bytes: 4096,
            reuploaded_textures: 5,
            reuploaded_meshes: 6,
            reuploaded_bytes: 8192,
            waits: 7,
        };
        let figures = BudgetFigures {
            flush: 75,
            budget: 5_368_709_120,
            viewer: 1_000,
            play: 2_000,
            reclaimed: &reclaimed,
        };
        assert_eq!(
            figures.line(),
            "budget at flush 75: budget 5368709120 bytes, viewer held 1000 bytes, Play held \
             2000 bytes, given back 4096 bytes (3 textures, 1 render textures, 2 meshes), \
             uploaded again 8192 bytes (5 textures, 6 meshes), reclaims that waited 7"
        );
    }

    #[test]
    fn a_run_names_its_totals_on_the_twenty_fifth_flush_and_on_nothing_between() {
        let start = Instant::now();
        let mut report = GpuWorkReport {
            storage_budget: 1_000,
            reclaimed: Reclaimed {
                bytes: 64,
                waits: 2,
                ..Reclaimed::default()
            },
            ..GpuWorkReport::default()
        };
        let mut lines = Vec::new();
        for flush in 1..=50 {
            report.flushes = flush;
            lines.extend(report.budget_progress(300, 400, start));
        }
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].starts_with(
                "budget at flush 25: budget 1000 bytes, viewer held 300 bytes, Play held 400 bytes, given back 64 bytes"
            ),
            "{}",
            lines[0]
        );
        assert!(lines[1].starts_with("budget at flush 50: "), "{}", lines[1]);
        assert!(lines[1].ends_with("reclaims that waited 2"), "{}", lines[1]);
    }
}
