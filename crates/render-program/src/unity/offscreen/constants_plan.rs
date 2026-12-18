//! Where a frame's constant blocks go: into buffers that each fit the device, with blocks of equal
//! bytes sharing one slice.

use rustc_hash::FxHashMap;
use std::sync::Arc;

use super::build_metrics::BuildMetrics;
use super::error::OffscreenError;

mod segment;

pub(super) use segment::Segment;
use segment::{BlockEvent, BlockKind, SegmentLog};

/// The sizes a frame's constants must stay within.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ConstantsLimits {
    /// The largest block one draw binds.
    pub(super) block: u64,
    /// The largest buffer, which each chunk of the plan fills at most.
    pub(super) chunk: u64,
    /// The most bytes all the chunks may hold together.
    pub(super) total: u64,
}

/// Where a block's bytes are: the chunk (buffer) and the offset in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Placement {
    pub(super) chunk: usize,
    pub(super) offset: u64,
}

/// A push that put bytes in a chunk, to undo.
struct Placed {
    /// The chunk's length before the push, and whether the push opened the chunk.
    before: usize,
    opened: bool,
    hash: Option<blake3::Hash>,
    serial: u64,
}

/// A journal position can be reused after rollback, so its serial is never rewound.
#[derive(Clone, Copy)]
struct LivePlacement {
    at: Placement,
    len: usize,
    journal: usize,
    serial: u64,
}

/// Where a plan stands, to give back to [`ConstantsPlan::rollback`].
#[derive(Clone, Copy)]
pub(super) struct ConstantsMark {
    journal: usize,
    log: usize,
    total: u64,
}

struct IdentityMemo {
    _identity: Arc<()>,
    hash: blake3::Hash,
    placement: LivePlacement,
}

/// The constants of a frame's draws, as chunks that each fit one buffer.
///
/// A block goes at the next multiple of the uniform offset alignment of the last chunk, or at the
/// start of a new chunk when it does not fit there. A block whose bytes equal an earlier block's
/// takes that block's place.
pub(super) struct ConstantsPlan {
    chunks: Vec<Vec<u8>>,
    alignment: usize,
    limits: ConstantsLimits,
    total: u64,
    shared: FxHashMap<blake3::Hash, LivePlacement>,
    identities: FxHashMap<usize, IdentityMemo>,
    next_serial: u64,
    journal: Vec<Placed>,
    /// The blocks pushed and the ones that took an earlier slice, draws left out later included.
    blocks: usize,
    shared_blocks: usize,
    /// The blocks pushed while a segment is being noted.
    log: Option<SegmentLog>,
}

impl ConstantsPlan {
    pub(super) fn new(alignment: u32, limits: ConstantsLimits) -> Self {
        Self {
            chunks: Vec::new(),
            alignment: (alignment as usize).max(1),
            limits,
            total: 0,
            shared: FxHashMap::default(),
            identities: FxHashMap::default(),
            next_serial: 0,
            journal: Vec::new(),
            blocks: 0,
            shared_blocks: 0,
            log: None,
        }
    }

    /// The chunks, each the bytes of one buffer.
    pub(super) fn chunks(&self) -> &[Vec<u8>] {
        &self.chunks
    }

    /// The blocks pushed and how many of them took the slice of an earlier block, including those
    /// of draws that were taken back.
    pub(super) fn block_counts(&self) -> (usize, usize) {
        (self.blocks, self.shared_blocks)
    }

    /// The most bytes one chunk holds.
    pub(super) fn chunk_limit(&self) -> u64 {
        self.limits.chunk
    }

    /// The bytes of all the chunks, padding included.
    pub(super) fn total_bytes(&self) -> u64 {
        self.total
    }

    /// Where the next draw's constants start, to give back to [`rollback`](Self::rollback).
    pub(super) fn mark(&self) -> ConstantsMark {
        ConstantsMark {
            journal: self.journal.len(),
            log: self.log.as_ref().map_or(0, |log| log.events.len()),
            total: self.total,
        }
    }

    /// Takes back the blocks pushed since `mark`, for a draw that was left out after packing them.
    /// A block that shared an earlier slice put nothing in, so only the bytes it added go.
    pub(super) fn rollback(&mut self, mark: ConstantsMark) {
        if let Some(log) = &mut self.log {
            log.record_rollback(mark.log);
        }
        self.rewind(mark);
    }

    fn rewind(&mut self, mark: ConstantsMark) {
        while self.journal.len() > mark.journal {
            let Some(placed) = self.journal.pop() else {
                break;
            };
            if placed.opened {
                self.chunks.pop();
            } else if let Some(chunk) = self.chunks.last_mut() {
                chunk.truncate(placed.before);
            }
            if let Some(hash) = placed.hash {
                self.shared.remove(&hash);
            }
        }
        self.total = mark.total;
    }

    /// Places `slice` and says where.
    ///
    /// # Errors
    /// Fails when the block is larger than a binding or a buffer may be, or when the chunks would
    /// hold more than the limit. Neither is cured by another split, so the frame is refused at
    /// once, before the rest of its draws are packed.
    #[cfg(test)]
    pub(super) fn push(
        &mut self,
        slice: &[u8],
        metrics: Option<&BuildMetrics>,
    ) -> Result<Placement, OffscreenError> {
        self.push_identified(slice, None, metrics)
    }

    pub(super) fn push_identified(
        &mut self,
        slice: &[u8],
        identity: Option<Arc<()>>,
        metrics: Option<&BuildMetrics>,
    ) -> Result<Placement, OffscreenError> {
        let len = slice.len() as u64;
        let largest = self.limits.block.min(self.limits.chunk);
        if len > largest {
            return Err(OffscreenError::ConstantsTooLarge {
                len,
                limit: largest,
            });
        }
        self.blocks += 1;
        let identity = identity.map(|identity| (Arc::as_ptr(&identity) as usize, identity));
        let key = identity.as_ref().map(|(key, _)| *key);
        let memo = key.and_then(|key| self.identities.get(&key));
        if let Some(memo) = memo
            && self
                .journal
                .get(memo.placement.journal)
                .is_some_and(|p| p.serial == memo.placement.serial)
        {
            self.shared_blocks += 1;
            let at = memo.placement.at;
            Self::note(&mut self.log, (BlockKind::Shared, memo.hash, at), slice);
            return Ok(at);
        }
        let hash = memo.map_or_else(|| hash_bytes(slice, metrics), |memo| memo.hash);
        let (placement, kind) = if let Some(&same) = self.shared.get(&hash)
            && same.len == slice.len()
            && self.bytes_at(same.at, same.len) == Some(slice)
        {
            self.shared_blocks += 1;
            (same, BlockKind::Shared)
        } else {
            (self.place(slice, hash, metrics)?, BlockKind::New)
        };
        Self::note(&mut self.log, (kind, hash, placement.at), slice);
        if let Some((key, identity)) = identity {
            self.identities.insert(
                key,
                IdentityMemo {
                    _identity: identity,
                    hash,
                    placement,
                },
            );
        }
        Ok(placement.at)
    }

    /// Notes a successful push while a segment is being recorded.
    fn note(
        log: &mut Option<SegmentLog>,
        (kind, hash, at): (BlockKind, blake3::Hash, Placement),
        slice: &[u8],
    ) {
        if let Some(log) = log {
            log.events.push(BlockEvent {
                kind,
                hash,
                at,
                bytes: slice.into(),
            });
        }
    }

    fn place(
        &mut self,
        slice: &[u8],
        hash: blake3::Hash,
        metrics: Option<&BuildMetrics>,
    ) -> Result<LivePlacement, OffscreenError> {
        #[cfg(not(feature = "test-support"))]
        let _ = metrics;
        let last = self.chunks.last().map_or(0, Vec::len);
        let start = last.next_multiple_of(self.alignment);
        let opened = self.chunks.is_empty() || (start + slice.len()) as u64 > self.limits.chunk;
        let start = if opened { 0 } else { start };
        let added = if opened {
            slice.len()
        } else {
            start + slice.len() - last
        };
        let needed = self.total + added as u64;
        if needed > self.limits.total {
            return Err(OffscreenError::ConstantsOverBudget {
                needed,
                budget: self.limits.total,
            });
        }
        if opened {
            self.chunks.push(Vec::new());
        }
        #[cfg(feature = "test-support")]
        if let Some(metrics) = metrics {
            metrics
                .constant_placements
                .set(metrics.constant_placements.get() + 1);
        }
        let chunk_index = self.chunks.len() - 1;
        let chunk = &mut self.chunks[chunk_index];
        let before = if opened { 0 } else { chunk.len() };
        chunk.resize(start, 0);
        chunk.extend(slice);
        self.total = needed;
        let placement = LivePlacement {
            at: Placement {
                chunk: chunk_index,
                offset: start as u64,
            },
            len: slice.len(),
            journal: self.journal.len(),
            serial: self.next_serial,
        };
        self.next_serial += 1;
        // A hash already taken by other bytes is not registered, so those bytes keep their entry.
        let registered =
            if let std::collections::hash_map::Entry::Vacant(entry) = self.shared.entry(hash) {
                entry.insert(placement);
                Some(hash)
            } else {
                None
            };
        self.journal.push(Placed {
            before,
            opened,
            hash: registered,
            serial: placement.serial,
        });
        Ok(placement)
    }

    fn bytes_at(&self, placement: Placement, len: usize) -> Option<&[u8]> {
        let start = usize::try_from(placement.offset).ok()?;
        self.chunks
            .get(placement.chunk)?
            .get(start..start.checked_add(len)?)
    }
}

fn hash_bytes(slice: &[u8], metrics: Option<&BuildMetrics>) -> blake3::Hash {
    #[cfg(not(feature = "test-support"))]
    let _ = metrics;
    #[cfg(feature = "test-support")]
    if let Some(metrics) = metrics {
        metrics
            .constant_hashes
            .set(metrics.constant_hashes.get() + 1);
    }
    blake3::hash(slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(chunk: u64, total: u64) -> ConstantsPlan {
        ConstantsPlan::new(
            4,
            ConstantsLimits {
                block: 64,
                chunk,
                total,
            },
        )
    }

    fn at(chunk: usize, offset: u64) -> Placement {
        Placement { chunk, offset }
    }

    #[test]
    fn a_block_starts_at_the_alignment_and_a_full_chunk_opens_the_next() {
        let mut plan = plan(16, 1024);
        assert_eq!(plan.push(&[1; 6], None).unwrap(), at(0, 0));
        assert_eq!(plan.push(&[2; 6], None).unwrap(), at(0, 8));
        assert_eq!(plan.push(&[3; 6], None).unwrap(), at(1, 0));
        assert_eq!(plan.chunks()[0].len(), 14);
        assert_eq!(plan.total_bytes(), 20);
    }

    #[test]
    fn equal_bytes_take_the_place_of_the_first() {
        let mut plan = plan(16, 1024);
        let first = plan.push(&[7; 8], None).unwrap();
        plan.push(&[8; 8], None).unwrap();
        assert_eq!(plan.push(&[7; 8], None).unwrap(), first);
        assert_eq!(plan.total_bytes(), 16);
        // The same bytes of another length are another block.
        assert_ne!(plan.push(&[7; 4], None).unwrap(), first);
    }

    #[test]
    fn taking_back_a_draw_takes_back_what_it_added_and_the_slices_it_made() {
        let mut plan = plan(16, 1024);
        plan.push(&[1; 8], None).unwrap();
        let mark = plan.mark();
        plan.push(&[2; 8], None).unwrap();
        plan.push(&[3; 8], None).unwrap();
        plan.rollback(mark);
        assert_eq!(plan.chunks().len(), 1);
        assert_eq!(plan.total_bytes(), 8);
        // The rolled-back bytes are placed afresh, not found at their old place.
        assert_eq!(plan.push(&[3; 8], None).unwrap(), at(0, 8));
        assert_eq!(plan.push(&[1; 8], None).unwrap(), at(0, 0));
    }

    #[test]
    fn a_rolled_back_identity_never_reuses_a_replaced_placement() {
        let mut plan = plan(64, 1024);
        let identity = Arc::new(());
        plan.push(&[1; 8], None).unwrap();
        let mark = plan.mark();
        plan.push_identified(&[2; 8], Some(identity.clone()), None)
            .unwrap();
        plan.rollback(mark);
        plan.push(&[3; 8], None).unwrap();

        assert_eq!(
            plan.push_identified(&[2; 8], Some(identity), None).unwrap(),
            at(0, 16)
        );
        assert_eq!(
            plan.chunks()[0],
            [
                1, 1, 1, 1, 1, 1, 1, 1, 3, 3, 3, 3, 3, 3, 3, 3, 2, 2, 2, 2, 2, 2, 2, 2
            ]
        );
    }

    #[test]
    fn a_skipped_draw_can_share_only_with_the_same_prefix_on_replay() {
        let mut original = plan(16, 32);
        original.push(&[1; 8], None).unwrap();
        let start = original.start_segment();
        original.push(&[2; 8], None).unwrap();
        let skip = original.mark();
        original.push(&[3; 8], None).unwrap();
        original.push(&[1; 8], None).unwrap();
        original.rollback(skip);
        let segment = original.finish_segment(start);

        let mut unchanged = plan(16, 32);
        unchanged.push(&[1; 8], None).unwrap();
        assert!(unchanged.replay(&segment));
        assert_eq!(unchanged.block_counts(), (4, 1));
        assert_eq!(unchanged.chunks(), original.chunks());

        // With a changed prefix the tentative block lands before sharing fails. With the
        // original prefix and a tighter budget only the emitted block fits.
        for (prefix, budget) in [(9, 32), (1, 16)] {
            let mut changed = plan(16, budget);
            changed.push(&[prefix; 8], None).unwrap();
            assert!(!changed.replay(&segment));
            assert_eq!(changed.block_counts(), (1, 0));
            assert_eq!(changed.chunks(), &[vec![prefix; 8]]);
            assert_eq!(changed.total_bytes(), 8);
            assert_eq!(changed.push(&[3; 8], None).unwrap(), at(0, 8));
            assert_eq!(changed.block_counts(), (2, 0));
        }
    }

    #[test]
    fn a_block_that_fits_no_buffer_is_refused_with_the_sizes() {
        let mut plan = plan(16, 1024);
        let error = plan.push(&[0; 17], None).unwrap_err();
        assert!(matches!(
            error,
            OffscreenError::ConstantsTooLarge { len: 17, limit: 16 }
        ));
        let mut plan = ConstantsPlan::new(
            4,
            ConstantsLimits {
                block: 8,
                chunk: 1024,
                total: 1024,
            },
        );
        let error = plan.push(&[0; 9], None).unwrap_err();
        assert!(matches!(
            error,
            OffscreenError::ConstantsTooLarge { len: 9, limit: 8 }
        ));
    }

    #[test]
    fn constants_past_the_total_are_refused_where_they_pass_it() {
        let mut plan = plan(16, 24);
        plan.push(&[1; 16], None).unwrap();
        let error = plan.push(&[2; 16], None).unwrap_err();
        assert!(matches!(
            error,
            OffscreenError::ConstantsOverBudget {
                needed: 32,
                budget: 24
            }
        ));
        assert_eq!(plan.total_bytes(), 16, "the refused block added nothing");
    }
}
