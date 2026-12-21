//! The flush of every batch before a frame's views, which skips a scene at rest.
//!
//! [`InstanceBatch::is_settled`] reads a batch's dirty slots, buffer flag, pending history and
//! buffers. Those change only through the counters in [`Stamp`] (see `ready_memo`), and through
//! `track_previous`, which decides whether the previous-transform buffer is needed. A flush that
//! finds every batch settled has written, copied and published nothing, so it remembers the
//! stamp and `track_previous` it saw, and the next flush at the same pair has nothing to find.
//! A flush that did anything remembers nothing; the scene is checked again by the next one.
#[cfg(test)]
mod test_hooks;
use worldrunner_render_post::PrepareContext;

use super::ready_memo::Stamp;
use super::{InstanceWrite, Instances, history};

#[derive(Debug, Default)]
pub(super) struct SettledMemo {
    /// The counters and `track_previous` at which a flush found every batch settled.
    at: Option<(Stamp, bool)>,
    /// How many flushes looped over the batches.
    #[cfg(test)]
    loops: usize,
}

impl SettledMemo {
    fn holds(&self, stamp: Stamp, track_previous: bool) -> bool {
        self.at == Some((stamp, track_previous))
    }
}

impl Instances {
    /// Stages the uploads of every batch that has work and returns the slot ranges written. The
    /// history candidates of this flush are appended to `candidates`.
    pub(crate) fn flush_all(
        &mut self,
        context: &mut PrepareContext<'_>,
        candidates: &mut Vec<history::Candidate>,
    ) -> Vec<InstanceWrite> {
        let track = self.track_previous;
        let stamp = Stamp::of_totals(&self.totals);
        if self.settled.holds(stamp, track) {
            debug_assert!(self.batches.values().all(|batch| batch.is_settled(track)));
            return Vec::new();
        }
        #[cfg(test)]
        {
            self.settled.loops += 1;
        }
        let mut writes = Vec::new();
        let mut settled = true;
        for (&(_, mesh, material), batch) in &mut self.batches {
            if batch.is_settled(track) {
                continue;
            }
            settled = false;
            let (ranges, candidate) =
                super::batch::flush_prepared(batch, context, &self.census, track);
            candidates.extend(candidate);
            for instances in ranges {
                writes.push(InstanceWrite {
                    mesh,
                    material,
                    instances,
                });
            }
        }
        if settled {
            self.settled.at = Some((stamp, track));
        }
        writes
    }
}
