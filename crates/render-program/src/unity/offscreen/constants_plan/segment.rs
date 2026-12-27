//! The blocks one draw list put in a constants plan, kept so a later build can put them there again
//! without packing, hashing or visiting a draw.

use std::ops::Range;
use std::sync::Arc;

use super::{BuildMetrics, ConstantsPlan, Placement, Tail, hash_bytes};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockKind {
    /// The block's bytes went at the end of a chunk.
    New,
    /// The block took the slice of an earlier block with the same bytes.
    Shared,
}

/// One block a list pushed and where it went.
#[derive(Clone)]
pub(super) struct BlockEvent {
    pub(super) kind: BlockKind,
    pub(super) hash: blake3::Hash,
    pub(super) at: Placement,
    /// Shared between a held segment and the segments repacked from it, so a repack copies only
    /// the bytes it changes.
    pub(super) bytes: Arc<[u8]>,
}

#[derive(Default, Clone)]
pub(super) struct SegmentLog {
    pub(super) events: Vec<BlockEvent>,
    // Non-overlapping ranges, one for each skipped draw that pushed blocks.
    rollbacks: Vec<Range<usize>>,
}

impl SegmentLog {
    pub(super) fn record_rollback(&mut self, start: usize) {
        let end = self.events.len();
        if start < end {
            self.rollbacks.push(start..end);
        }
    }
}

/// The pushes of a list in order, including those of skipped draws, and how the plan counted them.
#[derive(Clone)]
pub(in crate::unity::offscreen) struct Segment {
    log: SegmentLog,
    blocks: usize,
    shared: usize,
    /// Where the plan ended after the list.
    end: Option<Tail>,
}

impl Segment {
    /// Where the plan ended after the list.
    pub(in crate::unity::offscreen) fn end(&self) -> Option<Tail> {
        self.end
    }

    /// The pushes the list made, including those of skipped draws.
    pub(in crate::unity::offscreen) fn pushes(&self) -> usize {
        self.log.events.len()
    }

    /// The same pushes with the bytes of each push `changed` names replaced, and each replaced
    /// block hashed again. A push keeps its kind: the plan decides on replay whether the new bytes
    /// still land as it did.
    pub(in crate::unity::offscreen) fn with_bytes(
        &self,
        changed: impl IntoIterator<Item = (usize, Box<[u8]>)>,
        metrics: Option<&BuildMetrics>,
    ) -> Self {
        let mut next = self.clone();
        for (push, bytes) in changed {
            let event = &mut next.log.events[push];
            if *event.bytes != *bytes {
                event.hash = hash_bytes(&bytes, metrics);
                event.bytes = bytes.into();
            }
        }
        next
    }

    /// The bytes the push `push` put in the plan.
    pub(in crate::unity::offscreen) fn bytes(&self, push: usize) -> &[u8] {
        &self.log.events[push].bytes
    }
}

impl ConstantsPlan {
    /// Starts noting the blocks pushed from here on, and says where the counts stand.
    pub(in crate::unity::offscreen) fn start_segment(&mut self) -> (usize, usize) {
        self.log = Some(SegmentLog::default());
        (self.blocks, self.shared_blocks)
    }

    /// The pushes and rollbacks since [`start_segment`](Self::start_segment).
    pub(in crate::unity::offscreen) fn finish_segment(&mut self, start: (usize, usize)) -> Segment {
        Segment {
            log: self.log.take().unwrap_or_default(),
            blocks: self.blocks - start.0,
            shared: self.shared_blocks - start.1,
            end: self.tail(),
        }
    }

    /// Keeps the lists after a list planned again where they were: the plan ends no earlier than
    /// `previous`, the end the list had when the lists after it were planned, and the segment
    /// takes the end it now has.
    pub(in crate::unity::offscreen) fn stabilize(
        &mut self,
        segment: &mut Segment,
        previous: Option<Tail>,
    ) {
        self.hold_to(previous);
        segment.end = self.tail();
    }

    /// Puts the blocks of `segment` in the plan as the push of each did, when every one lands where
    /// it landed before: a new block at the same place with no equal block in the plan now, and a
    /// shared block on the same bytes at the same place. Skipped draws must pass the same checks
    /// before their placements are taken back. On a mismatch, rewind and plan the list afresh.
    pub(in crate::unity::offscreen) fn replay(&mut self, segment: &Segment) -> bool {
        let mark = self.mark();
        if !self.replay_log(&segment.log) {
            self.rewind(mark);
            return false;
        }
        self.hold_to(segment.end);
        self.blocks += segment.blocks;
        self.shared_blocks += segment.shared;
        true
    }

    fn replay_log(&mut self, log: &SegmentLog) -> bool {
        let largest = self.limits.block.min(self.limits.chunk);
        let mut from = 0;
        for range in &log.rollbacks {
            if !self.replay_blocks(&log.events[from..range.start], largest) {
                return false;
            }
            let mark = self.mark();
            let agreed = self.replay_blocks(&log.events[range.clone()], largest);
            self.rewind(mark);
            if !agreed {
                return false;
            }
            from = range.end;
        }
        self.replay_blocks(&log.events[from..], largest)
    }

    fn replay_blocks(&mut self, events: &[BlockEvent], largest: u64) -> bool {
        events.iter().all(|event| self.holds(event, largest))
    }

    fn holds(&mut self, event: &BlockEvent, largest: u64) -> bool {
        if event.bytes.len() as u64 > largest {
            return false;
        }
        match event.kind {
            BlockKind::Shared => self.shared.get(&event.hash).is_some_and(|same| {
                // The shared map is keyed by the block's blake3 hash, so equal hash and length
                // identify the held bytes without repeating the byte comparison on replay.
                same.at == event.at && same.len == event.bytes.len()
            }),
            BlockKind::New => {
                !self.shared.contains_key(&event.hash)
                    && self
                        .place(&event.bytes, event.hash, None)
                        .is_ok_and(|placed| placed.at == event.at)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ConstantsLimits, ConstantsPlan};
    use super::Arc;

    #[test]
    fn a_repacked_segment_shares_the_bytes_of_pushes_it_did_not_change() {
        let mut plan = ConstantsPlan::new(
            4,
            ConstantsLimits {
                block: 64,
                chunk: 1024,
                total: 4096,
            },
        );
        let start = plan.start_segment();
        plan.push(&[1; 8], None).unwrap();
        plan.push(&[2; 8], None).unwrap();
        let held = plan.finish_segment(start);

        let next = held.with_bytes([(1, vec![3; 8].into_boxed_slice())], None);

        assert!(Arc::ptr_eq(
            &held.log.events[0].bytes,
            &next.log.events[0].bytes
        ));
        assert_eq!(next.bytes(1), [3; 8]);
        assert_eq!(held.bytes(1), [2; 8]);
    }

    #[test]
    fn a_shared_segment_is_refused_when_its_earlier_block_moves_or_disappears() {
        let mut original = ConstantsPlan::new(
            4,
            ConstantsLimits {
                block: 64,
                chunk: 1024,
                total: 4096,
            },
        );
        original.push(&[1; 8], None).unwrap();
        let start = original.start_segment();
        original.push(&[1; 8], None).unwrap();
        let shared = original.finish_segment(start);

        let mut moved = ConstantsPlan::new(
            4,
            ConstantsLimits {
                block: 64,
                chunk: 1024,
                total: 4096,
            },
        );
        let moved_start = moved.start_segment();
        moved.push(&[2; 8], None).unwrap();
        moved.push(&[1; 8], None).unwrap();
        let moved_segment = moved.finish_segment(moved_start);
        assert_eq!(moved_segment.bytes(1), [1; 8]);
        assert_ne!(moved_segment.log.events[1].at, shared.log.events[0].at);
        assert!(!moved.replay(&shared));
        assert!(original.replay(&shared));

        let mut absent = ConstantsPlan::new(
            4,
            ConstantsLimits {
                block: 64,
                chunk: 1024,
                total: 4096,
            },
        );
        assert!(!absent.replay(&shared));
    }
}
