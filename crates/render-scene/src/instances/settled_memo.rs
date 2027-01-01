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
use super::{BatchKey, InstanceWrite, Instances, batch, history};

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

// Even a fitting batch must wait for commit: staging a write also registers its
// publication on the caller's encoder, which may be submitted after a refusal.
#[derive(Default)]
struct PendingBatches {
    growths: Vec<(BatchKey, Option<batch::Growth>)>,
}

enum Flush<'a> {
    Borrowed(&'a mut PendingBatches),
    Direct(&'a mut Vec<history::Candidate>),
}

impl Instances {
    pub(crate) fn prepare_borrowed(
        &mut self,
        context: &mut PrepareContext<'_>,
    ) -> Result<(), worldrunner_render_gpu::census::MemoryRefusal> {
        let mut pending = PendingBatches::default();
        self.flush_batches(context, Flush::Borrowed(&mut pending))?;
        if !pending.growths.is_empty() {
            context.hold_resource(self.scene, pending);
        }
        Ok(())
    }

    /// Install all replacements and stage the corresponding writes after preparation closes.
    pub(crate) fn commit_borrowed(
        &mut self,
        context: &mut PrepareContext<'_>,
        candidates: &mut Vec<history::Candidate>,
    ) {
        let Some(pending) = context.take_resource::<PendingBatches>(self.scene) else {
            return;
        };
        for (key, growth) in pending.growths {
            let batch = self
                .batches
                .get_mut(&key)
                .expect("prepared batch remains present");
            let (_, candidate) =
                batch::flush_installed(batch, context, self.track_previous, growth);
            candidates.extend(candidate);
        }
    }

    /// Stages all batch work and records the same settled stamp for either preparation path.
    pub(crate) fn flush_all(
        &mut self,
        context: &mut PrepareContext<'_>,
        candidates: &mut Vec<history::Candidate>,
    ) -> Result<Vec<InstanceWrite>, worldrunner_render_gpu::census::MemoryRefusal> {
        self.flush_batches(context, Flush::Direct(candidates))
    }

    fn flush_batches(
        &mut self,
        context: &mut PrepareContext<'_>,
        mut flush: Flush<'_>,
    ) -> Result<Vec<InstanceWrite>, worldrunner_render_gpu::census::MemoryRefusal> {
        let track = self.track_previous;
        let stamp = Stamp::of_totals(&self.totals);
        if self.settled.holds(stamp, track) {
            debug_assert!(self.batches.values().all(|batch| batch.is_settled(track)));
            return Ok(Vec::new());
        }
        #[cfg(test)]
        {
            self.settled.loops += 1;
        }
        let mut writes = Vec::new();
        let mut settled = true;
        for (&key @ (_, mesh, material), batch) in &mut self.batches {
            if batch.is_settled(track) {
                continue;
            }
            settled = false;
            let growth = batch::prepare_growth(batch, context.device(), &self.census, track)?;
            match &mut flush {
                Flush::Borrowed(pending) => pending.growths.push((key, growth)),
                Flush::Direct(candidates) => {
                    let (ranges, candidate) = batch::flush_installed(batch, context, track, growth);
                    candidates.extend(candidate);
                    append_writes(&mut writes, mesh, material, ranges);
                }
            }
        }
        if settled {
            self.settled.at = Some((stamp, track));
        }
        Ok(writes)
    }
}

fn append_writes(
    writes: &mut Vec<InstanceWrite>,
    mesh: usize,
    material: usize,
    ranges: Vec<std::ops::Range<u32>>,
) {
    writes.extend(ranges.into_iter().map(|instances| InstanceWrite {
        mesh,
        material,
        instances,
    }));
}
