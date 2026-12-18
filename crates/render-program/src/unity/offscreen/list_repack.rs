//! A retained list whose only changed inputs are values its constants read, from a global, a
//! per-draw layer, a property block, a material or the list's view, keeps its operation and packs
//! those constants again.
//!
//! Planning a list notes each constant block it pushes: the program's buffer, the item and
//! instances it was packed for, and whether a global can supply any of its members. A list that
//! is replayed under other values packs again each block that can differ, from the same inputs
//! the planner uses and with the planner's own packing, and puts the bytes where the blocks went.
//! The constants plan accepts them only where a cold build would put them at the same place with
//! the same sharing, so the frame holds the bytes a cold build makes, and the finished
//! operation, which names buffers and offsets and no values, is the one the list had.

use std::sync::Arc;

use super::build_metrics::BuildSpan;
use super::constant_sets::DerivedSets;
use super::constants_plan::Segment;
use super::dots::DotsDraw;
use super::frame::{DrawList, Instances, OffscreenFrame};
use super::list_stamp::material_of;
use super::packed_blocks::{GlobalScope, PackedBlocks};
use super::plan::{ProgramEntry, Services};
use super::steps::{DrawLayers, Globals};

/// One pushed block whose bytes a global value can change, and what packs it again.
struct RepackBlock {
    /// Its place among the list's pushes.
    push: usize,
    /// The item of the list it was packed for, and where in its batch, for a draw of one.
    item: usize,
    from: Option<usize>,
    entry: Arc<ProgramEntry>,
    index: usize,
    min_len: usize,
    /// Whether the globals, or a layer below them, can supply a member. A block that none can
    /// supply changes only with the values of the draw's own layers.
    reads_globals: bool,
    /// The members no layer had a value for.
    missing: Vec<String>,
}

/// What planning the list in hand has pushed so far.
#[derive(Default)]
pub(super) struct RepackLog {
    active: bool,
    item: usize,
    pushes: usize,
    blocks: Vec<RepackBlock>,
}

impl RepackLog {
    /// Starts noting the blocks of a list, when the build keeps what planning it leaves.
    pub(super) fn start(&mut self, active: bool) {
        *self = Self {
            active,
            ..Self::default()
        };
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    /// Notes that the blocks pushed from here on are the item's.
    pub(super) fn at_item(&mut self, item: usize) {
        self.item = item;
    }

    /// Notes the next push, a block of the program, constant and size `block`. `reads_globals`
    /// tells whether a global can supply any of its members.
    pub(super) fn note(
        &mut self,
        (entry, index, min_len): (&Arc<ProgramEntry>, usize, usize),
        reads_globals: bool,
        from: Option<usize>,
        missing: &[String],
    ) {
        self.blocks.push(RepackBlock {
            push: self.pushes,
            item: self.item,
            from,
            entry: Arc::clone(entry),
            index,
            min_len,
            reads_globals,
            missing: missing.to_vec(),
        });
        self.pushes += 1;
    }

    /// Notes a push that nothing packs again, which keeps the list from being repacked.
    #[cfg(test)]
    fn note_unpackable(&mut self) {
        self.pushes += 1;
    }

    /// What repacks the list whose segment holds `pushes`, when every push was noted.
    pub(super) fn finish(&mut self, pushes: usize) -> Option<RepackPlan> {
        let log = std::mem::take(self);
        (log.active && log.pushes == pushes).then_some(RepackPlan { blocks: log.blocks })
    }
}

/// The constant blocks of one list that a global value or a value of a draw's layers can change.
pub(super) struct RepackPlan {
    blocks: Vec<RepackBlock>,
}

/// Which blocks of a list differ in what they read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reach {
    /// Only a global value differs, so only the blocks a global can supply are packed again.
    Globals,
    /// A value of a draw's layers differs, which any block can read.
    Draws,
}

impl RepackPlan {
    /// The constants `held` pushed, with each block `reach` covers packed again under `globals`,
    /// or `None` when a block would not come out as the same kind of block, which a build plans
    /// afresh.
    pub(super) fn segment(
        &self,
        svc: &mut Services<'_>,
        frame: &OffscreenFrame,
        (list, globals): (&DrawList, Globals<'_>),
        (held, reach): (&Segment, Reach),
    ) -> Option<Segment> {
        let _span = BuildSpan::start(svc.metrics.map(|metrics| &metrics.pack_constants));
        let mut blocks = PackedBlocks::default();
        let mut changed = Vec::with_capacity(self.blocks.len());
        for block in &self.blocks {
            if reach == Reach::Globals && !block.reads_globals {
                continue;
            }
            let bytes = block.pack(svc, frame, (list, globals), &mut blocks)?;
            let before = held.bytes(block.push);
            if bytes.len() != before.len() {
                return None;
            }
            if *bytes != *before {
                changed.push((block.push, bytes));
            }
        }
        Some(held.with_bytes(changed, svc.metrics))
    }
}

impl RepackBlock {
    /// The bytes the planner packs for the block under the globals now in force.
    fn pack(
        &self,
        svc: &mut Services<'_>,
        frame: &OffscreenFrame,
        (list, globals): (&DrawList, Globals<'_>),
        blocks: &mut PackedBlocks,
    ) -> Option<Box<[u8]>> {
        let item = list.draws.get(self.item)?;
        let renderer = frame.renderers.get(&item.renderer)?;
        let (_, material) = material_of(frame, renderer, item)?;
        let draw = DrawLayers::new(
            renderer,
            material,
            item.slot,
            (Some(&item.per_draw), &list.values),
            globals.layer,
        );
        let dots = match (&item.instances, self.from) {
            (Instances::Count(_), None) => None,
            (Instances::Dots(batch), Some(from)) => Some(DotsDraw { batch, from }),
            _ => return None,
        };
        let buffer = &self.entry.constants.get(self.index)?.buffer;
        let sets = DerivedSets::new(
            (svc.textures, svc.undeclared_textures),
            (draw.all(), dots),
            buffer,
        )
        .ok()?;
        let stack = sets.stack(draw.all());
        let scope = GlobalScope {
            globals: &globals.layer.values,
            view: Some(&list.values.values),
        };
        let target = (&self.entry, self.index, self.min_len);
        let block = svc.packed_block(scope, target, &stack, blocks).ok()?;
        (block.packed.missing == self.missing).then(|| block.packed.bytes.as_slice().into())
    }
}

#[cfg(test)]
mod tests {
    use super::RepackLog;

    #[test]
    fn a_list_is_repackable_only_when_every_push_was_noted() {
        let mut log = RepackLog::default();
        log.start(true);
        log.note_unpackable();
        log.note_unpackable();
        assert!(log.finish(2).is_some());

        log.start(true);
        log.note_unpackable();
        assert!(log.finish(2).is_none(), "a push that was not noted");

        log.start(false);
        log.note_unpackable();
        assert!(log.finish(1).is_none(), "a build that keeps no lists");
    }

    #[test]
    fn finishing_spends_the_log() {
        let mut log = RepackLog::default();
        log.start(true);
        assert!(log.finish(0).is_some());
        assert!(!log.is_active());
    }
}
