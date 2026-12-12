//! The blocks one draw list put in a constants plan, kept so a later build can put them there again
//! without packing, hashing or visiting a draw.

use super::{ConstantsPlan, Placement};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockKind {
    /// The block's bytes went at the end of a chunk.
    New,
    /// The block took the slice of an earlier block with the same bytes.
    Shared,
}

/// One block a list pushed and where it went.
pub(super) struct BlockEvent {
    pub(super) kind: BlockKind,
    pub(super) hash: blake3::Hash,
    pub(super) at: Placement,
    pub(super) bytes: Box<[u8]>,
}

/// The blocks a list pushed that stayed in the plan, in order, and how the plan counted its
/// pushes, which include those of draws taken back.
pub(in crate::unity::offscreen) struct Segment {
    events: Vec<BlockEvent>,
    blocks: usize,
    shared: usize,
}

impl ConstantsPlan {
    /// Starts noting the blocks pushed from here on, and says where the counts stand.
    pub(in crate::unity::offscreen) fn start_segment(&mut self) -> (usize, usize) {
        self.log = Some(Vec::new());
        (self.blocks, self.shared_blocks)
    }

    /// The blocks pushed since [`start_segment`](Self::start_segment) that are still in the plan.
    pub(in crate::unity::offscreen) fn finish_segment(&mut self, start: (usize, usize)) -> Segment {
        Segment {
            events: self.log.take().unwrap_or_default(),
            blocks: self.blocks - start.0,
            shared: self.shared_blocks - start.1,
        }
    }

    /// Puts the blocks of `segment` in the plan as the push of each did, when every one lands where
    /// it landed before: a new block at the same place with no equal block in the plan now, and a
    /// shared block on the same bytes at the same place. Otherwise the plan is left as it was and
    /// the answer is `false`, so the list is planned afresh.
    pub(in crate::unity::offscreen) fn replay(&mut self, segment: &Segment) -> bool {
        let mark = self.mark();
        let largest = self.limits.block.min(self.limits.chunk);
        for event in &segment.events {
            if !self.holds(event, largest) {
                self.rollback(mark);
                return false;
            }
        }
        self.blocks += segment.blocks;
        self.shared_blocks += segment.shared;
        true
    }

    fn holds(&mut self, event: &BlockEvent, largest: u64) -> bool {
        if event.bytes.len() as u64 > largest {
            return false;
        }
        match event.kind {
            BlockKind::Shared => self.shared.get(&event.hash).is_some_and(|same| {
                same.at == event.at
                    && same.len == event.bytes.len()
                    && self.bytes_at(same.at, same.len) == Some(&*event.bytes)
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
