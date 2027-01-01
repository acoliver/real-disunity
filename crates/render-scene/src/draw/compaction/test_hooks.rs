//! Test-only hooks of this module's types, kept out of the production impls.

use super::*;

impl Compaction {}

impl CompactionBytes {
    pub fn total(self) -> u64 {
        self.mirror + self.views + self.runs + self.skin + self.indirect
    }
}

impl SceneGpu {
    /// Whether the scene draws compacted groups from indirect arguments, set by tests.
    pub(crate) fn set_indirect_draws_for_test(&self, supported: bool) {
        self.indirect_draws.store(supported);
    }

    pub(crate) fn set_cascade_culling_for_test(&self, enabled: bool) {
        self.cascade_culling.store(enabled);
    }

    pub(crate) fn cascade_cull_dispatches_for_test(&self, view: usize) -> usize {
        self.views[view].compaction.observed.cull_dispatches.load()
    }

    pub(crate) fn cascade_cull_matrix_for_test(&self, view: usize) -> Option<glam::Mat4> {
        self.views[view]
            .compaction
            .observed
            .cull_matrix
            .load()
            .map(|bits| glam::Mat4::from_cols_array(&bits.map(f32::from_bits)))
    }

    pub(crate) fn indirect_cull_ranges_for_test(&self, view: usize) -> Vec<(u32, u32)> {
        self.views[view]
            .compaction
            .committed
            .read()
            .indirect
            .as_ref()
            .map_or(&[][..], |indirect| indirect.records.as_ref())
            .iter()
            .map(|(group, _, _)| (group.slots.start, group.slots.end - group.slots.start))
            .collect()
    }

    pub(crate) fn indirect_args_buffer_for_test(&self, view: usize) -> Option<(Buffer, usize)> {
        self.views[view]
            .compaction
            .committed
            .read()
            .indirect
            .as_ref()
            .map(|indirect| (Buffer::clone(&indirect.buffer), indirect.records.len()))
    }

    /// The committed indirect argument records of `view`, paired with the group and indices.
    pub(in crate::draw) fn indirect_records_for_test(
        &self,
        view: usize,
    ) -> Vec<(
        (crate::instances::BatchKey, usize),
        std::ops::Range<u32>,
        IndirectArgs,
    )> {
        let resident = self.views[view].compaction.committed.read().clone();
        resident
            .indirect
            .as_ref()
            .map_or(&[][..], |indirect| indirect.records.as_ref())
            .iter()
            .map(|(group, indices, args)| ((group.key, group.lod), indices.clone(), *args))
            .collect()
    }

    /// The `(batch, LOD)` groups of the view's last published selection, in view order.
    pub(crate) fn published_groups_for_test(
        &self,
        view: usize,
    ) -> Option<Vec<(crate::instances::BatchKey, usize)>> {
        let selection = self.views[view].published.read();
        let plan = Plan::new(&selection.ranges)?;
        Some(
            plan.groups
                .iter()
                .map(|group| (group.key, group.lod))
                .collect(),
        )
    }

    /// The instance counts of the view's last published selection groups, in view order.
    pub(crate) fn published_group_counts_for_test(&self, view: usize) -> Option<Vec<u32>> {
        let selection = self.views[view].published.read();
        let plan = Plan::new(&selection.ranges)?;
        Some(
            plan.groups
                .iter()
                .map(|group| group.slots.end - group.slots.start)
                .collect(),
        )
    }

    /// Makes every view's culling parameters fail to allocate.
    pub(crate) fn refuse_cull_parameters_for_test(&self) {
        for view in &self.views {
            view.compaction.cull_parameters.refused.store(true);
        }
    }

    pub(crate) fn gathered_bounds_buffer_for_test(&self, view: usize) -> Option<Buffer> {
        self.views[view]
            .compaction
            .committed
            .read()
            .gathered_bounds()
            .cloned()
    }

    pub(crate) fn gathered_bounds_bytes_for_test(&self, view: usize) -> u64 {
        let plan = Plan::new(&self.views[view].published.read().ranges).expect("compactable view");
        u64::from(plan.total) * 32
    }

    pub(crate) fn gathered_bounds_for_test(&self, view: usize) -> Vec<[[u32; 4]; 2]> {
        let plan = Plan::new(&self.views[view].published.read().ranges).expect("compactable view");
        let mut expected = Vec::with_capacity(plan.total as usize);
        for copy in &plan.copies {
            let batch = &self.instances.batches[&copy.key];
            let bounds = batch.bounds.read();
            for slot in copy.source.clone() {
                let boxes = bounds.boxes(slot as usize);
                let mut minimum = boxes[0][0];
                let mut maximum = boxes[0][1];
                for bounds in &boxes[1..] {
                    minimum = minimum.min(bounds[0]);
                    maximum = maximum.max(bounds[1]);
                }
                expected.push([
                    minimum.extend(0.0).to_array().map(f32::to_bits),
                    maximum.extend(0.0).to_array().map(f32::to_bits),
                ]);
            }
        }
        expected
    }

    /// Sizes of the committed mirror, view buffers and run lists.
    pub(crate) fn compaction_bytes(&self) -> CompactionBytes {
        let pair = |current: &Buffer, previous: Option<&Buffer>| {
            current.size() + previous.map_or(0, Buffer::size)
        };
        let size =
            |buffer: &Option<Arc<Tracked<Buffer>>>| buffer.as_deref().map_or(0, |b| b.size());
        let committed = self.gather.mirror.committed.read();
        let mirror = committed.buffers.as_ref().map_or(0, |buffers| {
            pair(&buffers.current, buffers.previous.as_deref().map(|b| &**b))
        });
        let mut skin = committed
            .buffers
            .as_ref()
            .map_or(0, |buffers| size(&buffers.skin));
        let mut views = 0;
        let mut indirect = 0;
        for view in &self.views {
            let resident = view.compaction.committed.read();
            if let Some(buffers) = resident.buffers.as_ref() {
                views += pair(&buffers.current, buffers.previous.as_deref().map(|b| &**b));
                skin += size(&buffers.skin);
            }
            if let Some(indirect_resident) = resident.indirect.as_ref() {
                indirect += indirect_resident.buffer.size() + indirect_resident.bounds.size();
                indirect += indirect_resident
                    .culling
                    .as_ref()
                    .map_or(0, |culling| culling.groups.size() + culling.output.size());
            }
        }
        let runs = self
            .views
            .iter()
            .map(|view| view.compaction.scratch.read().bytes())
            .sum();
        CompactionBytes {
            mirror,
            views,
            runs,
            skin,
            indirect,
        }
    }

    /// Makes `view` gather again in its next frame, into the buffers it has.
    fn forget_gather(&mut self, view: usize) {
        let compaction = &self.views[view].compaction;
        compaction.committed.write().key = None;
        *compaction.drawing.write() = None;
    }

    /// Drops the buffers `view` gathers into.
    pub(crate) fn discard_view_buffers(&mut self, view: usize) {
        self.forget_gather(view);
        *self.views[view].compaction.committed.write() = Resident::default();
    }

    /// Drops the gather mirror and makes `view` gather again.
    pub(crate) fn discard_gather_mirror(&mut self, view: usize) {
        self.forget_gather(view);
        self.gather.mirror = mirror::Mirror::default();
    }

    /// Drops the run list of `view` and makes it gather again.
    pub(crate) fn discard_run_list(&mut self, view: usize) {
        self.forget_gather(view);
        *self.views[view].compaction.scratch.write() = gather::Scratch::default();
    }

    /// The key the committed gather of `view` was staged for, as text.
    pub(crate) fn committed_compaction_key(&self, view: usize) -> Option<String> {
        let key = self.views[view].compaction.committed.read().key;
        key.map(|key| format!("{key:?}"))
    }

    /// Where the lists a view's gathers reuse live and how much each holds.
    pub(crate) fn scratch_buffers(&self, view: usize) -> Vec<(usize, usize)> {
        let compaction = &self.views[view].compaction;
        let mut buffers = compaction.workspace.read().buffers().to_vec();
        buffers.push(compaction.scratch.read().bytes_buffer());
        buffers
    }

    /// How many batches `gather_sources` checked one by one.
    pub(crate) fn source_checks(&self) -> usize {
        self.gather.source_checks.load()
    }

    /// How many times the gather mirror checked batch ranges one by one.
    pub(crate) fn mirror_scans(&self) -> usize {
        self.gather.mirror.scans()
    }

    /// How many batch ranges those checks started from: the keys the mirror was not known to hold.
    pub(crate) fn mirror_checked(&self) -> usize {
        self.gather.mirror.checked()
    }

    /// The committed gather mirror, for comparison.
    pub(crate) fn committed_mirror(&self) -> mirror::Snapshot {
        self.gather.mirror.snapshot()
    }

    /// Selected ranges and (batch, LOD) groups of the view's last published selection.
    pub(crate) fn published_ranges_and_groups(&self, view: usize) -> (usize, usize) {
        let selection = self.views[view].published.read();
        let groups = Plan::new(&selection.ranges).map_or(0, |plan| plan.groups.len());
        (selection.ranges.len(), groups)
    }

    /// The committed view buffers of `view` and, for each range of its last published
    /// selection, the batch buffers and offsets a plain buffer copy of that range would use.
    pub(crate) fn committed_gather(&self, view: usize) -> CommittedGather {
        let resident = self.views[view].compaction.committed.read().clone();
        let buffers = resident.buffers.expect("committed view buffers");
        let plan = Plan::new(&self.views[view].published.read().ranges).expect("compactable");
        let copies = plan
            .copies
            .iter()
            .map(|copy| {
                let batch = &self.instances.batches[&copy.key];
                GatherCopy {
                    current: batch
                        .buffer
                        .as_deref()
                        .cloned()
                        .expect("flushed instance buffer"),
                    previous: batch.previous.as_deref().cloned(),
                    source: u64::from(copy.source.start) * STRIDE,
                    destination: u64::from(copy.destination) * STRIDE,
                    bytes: u64::from(copy.source.end - copy.source.start) * STRIDE,
                    skin: batch.skin.as_ref().map(|stream| SkinCopy {
                        buffer: stream
                            .buffer
                            .as_deref()
                            .cloned()
                            .expect("flushed skin stream"),
                        source: u64::from(copy.source.start) * SKIN_STRIDE,
                        destination: u64::from(copy.destination) * SKIN_STRIDE,
                        bytes: u64::from(copy.source.end - copy.source.start) * SKIN_STRIDE,
                    }),
                }
            })
            .collect();
        CommittedGather {
            current: Buffer::clone(&buffers.current),
            previous: buffers.previous.as_deref().map(|b| Buffer::clone(b)),
            skin: buffers.skin.as_deref().map(|b| Buffer::clone(b)),
            bytes: u64::from(plan.total) * STRIDE,
            skin_bytes: u64::from(plan.total) * SKIN_STRIDE,
            keys: plan
                .groups
                .iter()
                .map(|group| (group.key, group.lod))
                .collect(),
            copies,
        }
    }
}

/// What tests can see of a view's compaction.
#[derive(Debug, Default)]
pub(crate) struct Observed {
    /// Selected ranges gathered so far.
    pub staged: crossbeam_utils::atomic::AtomicCell<usize>,
    /// Draws of the view that used the compacted groups.
    pub compacted_draws: crossbeam_utils::atomic::AtomicCell<usize>,
    /// GPU cull dispatches recorded for this view.
    pub cull_dispatches: crossbeam_utils::atomic::AtomicCell<usize>,
    /// Last cascade matrix used by the view's GPU culler.
    pub cull_matrix: crossbeam_utils::atomic::AtomicCell<Option<[u32; 16]>>,
    /// Forces the ranged path, as the reference for pixel comparisons.
    pub ranged_only: crossbeam_utils::atomic::AtomicCell<bool>,
}

/// Bytes of the committed buffers compaction holds, by kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CompactionBytes {
    /// The mirror and its previous-transform half.
    pub mirror: u64,
    /// Every view's gathered records and previous transforms.
    pub views: u64,
    /// Every view's run list.
    pub runs: u64,
    /// The skin halves of the mirror and of every view's buffers.
    pub skin: u64,
    /// Every view's indirect argument, gathered bounds and cascade culling buffers.
    pub indirect: u64,
}

/// What a test needs to rebuild a view's gather with plain buffer copies.
pub(crate) struct CommittedGather {
    pub current: Buffer,
    pub previous: Option<Buffer>,
    /// The view's skin descriptors, present while the scene has skinned batches.
    pub skin: Option<Buffer>,
    /// Bytes of the view buffer the gather wrote.
    pub bytes: u64,
    /// Bytes of the view's skin buffer the gather wrote.
    pub skin_bytes: u64,
    /// (batch, LOD) of every group, in view buffer order.
    pub keys: Vec<(BatchKey, usize)>,
    pub copies: Vec<GatherCopy>,
}

/// One selected range as a buffer copy from its batch buffers.
pub(crate) struct GatherCopy {
    pub current: Buffer,
    pub previous: Option<Buffer>,
    pub source: u64,
    pub destination: u64,
    pub bytes: u64,
    /// The same range of the batch's skin stream, for a skinned batch.
    pub skin: Option<SkinCopy>,
}

/// One selected range as a buffer copy from its batch's skin stream.
pub(crate) struct SkinCopy {
    pub buffer: Buffer,
    pub source: u64,
    pub destination: u64,
    pub bytes: u64,
}
