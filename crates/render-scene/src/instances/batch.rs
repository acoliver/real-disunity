#[cfg(test)]
#[path = "batch_slot_flags_tests.rs"]
mod batch_slot_flags_tests;
#[cfg(test)]
mod test_hooks;
use std::collections::BTreeSet;
use std::ops::Range;
use worldrunner_render_gpu::census::MemoryRefusal;

use worldrunner_render_plan::SceneObject;
#[cfg(test)]
use worldrunner_render_plan::SceneTransform;

use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};
use worldrunner_render_gpu::submission::{Publications, TransactionStatus};

use super::skin_stream::SkinStream;
use super::slot_bounds::SlotBounds;
use super::staged_uploads::StagedUploads;
use super::totals::Totals;
use crate::geometry::{INSTANCE_BYTES as STRIDE, INSTANCE_OBJECT_ID_OFFSET, pack_object};

#[derive(Debug, Default)]
pub(crate) struct InstanceBatch {
    placements: Vec<Option<(SceneObject, bool)>>,
    /// Draw eligibility for each allocated slot.
    pub(crate) draw_flags: Vec<u8>,
    /// Number of slots with each draw eligibility bit set.
    flag_counts: [usize; 2],
    /// Union of the allocated slots' draw eligibility.
    pub(crate) view_flags: u8,
    object_ids: Vec<u32>,
    declared_object_ids: bool,
    free: BTreeSet<usize>,
    /// How many live placements have a fade band of their own, which fades fragments out of
    /// every draw of the batch.
    banded: usize,
    dirty: BTreeSet<usize>,
    pub bytes: Vec<u8>,
    uploaded: std::sync::Arc<parking_lot::RwLock<Vec<u8>>>,
    buffer_valid: std::sync::Arc<crossbeam_utils::atomic::AtomicCell<bool>>,
    encoded: Option<(Publications, u64)>,
    staged: StagedUploads,
    pub buffer: Option<Tracked<wgpu::Buffer>>,
    pub(crate) history: super::history::History,
    /// The previous-frame transform of every slot, same layout as `buffer`; velocity draws only.
    pub previous: Option<Tracked<wgpu::Buffer>>,
    /// The per-slot skin descriptors, present when the batch's mesh has a skinned level.
    pub skin: Option<SkinStream>,
    /// View-independent world bounds per slot, filled during selection.
    pub bounds: parking_lot::RwLock<SlotBounds>,
    /// Counts placement edits, so a cached view selection can tell that it is stale.
    edits: u64,
    /// Rises whenever a frame stages bytes into this batch's buffers or allocates them, so a
    /// copy of the buffer contents can tell that it is stale. Previous-transform bytes are
    /// rewritten a frame after an edit without `edits` changing.
    content: u64,
    /// The scene's sums of the counters above and of the history's, which this batch raises
    /// together with its own.
    totals: Totals,
}

/// A slot's flag when a camera view may draw it: it is visible and not shadow-only.
pub(crate) const CAMERA: u8 = 1;
/// A slot's flag when a view of casters may draw it: it is visible and casts a shadow.
pub(crate) const CASTER: u8 = 2;

/// The flags of a placement. A view tests one byte of a dense list per slot instead of reading
/// each placement, which is far larger and lies in memory of its own.
fn placement_flags(object: &SceneObject, visible: bool) -> u8 {
    #[cfg(test)]
    ROW_WORK.with(|work| work.set([work.get()[0] + 1, work.get()[1]]));
    (u8::from(visible && !object.shadow_only()) * CAMERA)
        | (u8::from(visible && object.casts_shadow()) * CASTER)
}

impl InstanceBatch {
    /// Makes `flags` those of the slot at `position` and keeps the union current.
    fn update_draw_flags(&mut self, position: usize, flags: u8) {
        let previous = std::mem::replace(&mut self.draw_flags[position], flags);
        self.view_flags = 0;
        for (count, bit) in self.flag_counts.iter_mut().zip([CAMERA, CASTER]) {
            *count = *count + usize::from(flags & bit != 0) - usize::from(previous & bit != 0);
            if *count != 0 {
                self.view_flags |= bit;
            }
        }
    }

    /// A batch of a skinned mesh, which keeps a skin descriptor for each slot.
    pub fn skinned() -> Self {
        Self {
            skin: Some(SkinStream::default()),
            ..Self::default()
        }
    }

    /// Stores the skin descriptor of `position` and marks the slot for upload.
    ///
    /// A pose change leaves the packed placement unchanged, so the slot is dirty through its
    /// descriptor alone.
    pub fn set_skin(&mut self, position: usize, descriptor: [u32; 4]) {
        let stream = self
            .skin
            .as_mut()
            .expect("a skinned batch has a skin stream");
        stream.set(position, descriptor);
        self.edited();
        self.dirty.insert(position);
    }

    /// Whether a copy must replace this owner's staged bytes or the submitted baseline.
    fn slot_pending(&self, position: usize, owner: Option<&Publications>) -> bool {
        let range = position * STRIDE..(position + 1) * STRIDE;
        let skin = self.skin.as_ref().and_then(|stream| {
            let start = position * crate::skinning::SKIN_INSTANCE_BYTES;
            stream
                .bytes
                .get(start..start + crate::skinning::SKIN_INSTANCE_BYTES)
        });
        self.staged
            .differs(owner, position, &self.bytes[range], skin)
            .unwrap_or_else(|| self.slot_unpublished(position))
    }

    fn slot_unpublished(&self, position: usize) -> bool {
        let range = position * STRIDE..(position + 1) * STRIDE;
        self.uploaded.read().get(range.clone()) != Some(&self.bytes[range])
            || self
                .skin
                .as_ref()
                .is_some_and(|stream| stream.differs(position))
    }

    /// Resets remain pending until a final-colour submission publishes them.
    pub fn reset_velocity_history(&mut self) {
        let slots: Vec<_> = self.placements().map(|(slot, _, _)| slot).collect();
        self.history.reset(slots);
    }

    pub(crate) fn publication_key(&self) -> worldrunner_render_gpu::submission::capture::WriteKey {
        crate::compositor::publication::key(&self.uploaded)
    }

    pub fn add(&mut self, object: SceneObject, visible: bool) -> usize {
        let position = self.free.pop_first().unwrap_or_else(|| {
            let position = self.placements.len();
            u32::try_from(position + 1).expect("instance batch exceeds draw range");
            self.placements.push(None);
            self.draw_flags.push(0);
            self.object_ids.push(0);
            self.bytes.resize((position + 1) * STRIDE, 0);
            position
        });
        self.placements[position] = Some((object, visible));
        self.update_draw_flags(position, placement_flags(&object, visible));
        self.banded += usize::from(object.fade().is_some());
        self.edited();
        self.bounds.get_mut().invalidate(position);
        self.history.add(position);
        self.pack(position, None);
        position
    }

    pub(super) fn set_object_id(&mut self, position: usize, id: u32) {
        self.object_ids[position] = id;
        if self.declared_object_ids {
            self.write_object_id(position);
        }
    }

    pub(super) fn set_declared_object_ids(&mut self, declared: bool) {
        if self.declared_object_ids == declared {
            return;
        }
        self.declared_object_ids = declared;
        for position in 0..self.placements.len() {
            if self.placements[position].is_some() {
                self.repack(position);
            }
        }
    }

    fn repack(&mut self, position: usize) {
        let mut packed = pack_object(self.get(position).0);
        if self.declared_object_ids {
            Self::write_id_bytes(&mut packed, self.object_ids[position]);
        }
        let start = position * STRIDE;
        if self.bytes[start..start + STRIDE] != packed {
            self.bytes[start..start + STRIDE].copy_from_slice(&packed);
            self.dirty.insert(position);
        }
    }

    fn write_object_id(&mut self, position: usize) {
        let start = position * STRIDE;
        let end = start + STRIDE;
        let id_start = start + INSTANCE_OBJECT_ID_OFFSET;
        let id_end = id_start + std::mem::size_of::<u32>();
        if self.bytes[id_start..id_end] != self.object_ids[position].to_le_bytes() {
            Self::write_id_bytes(&mut self.bytes[start..end], self.object_ids[position]);
            self.dirty.insert(position);
        }
    }

    fn write_id_bytes(bytes: &mut [u8], id: u32) {
        let start = INSTANCE_OBJECT_ID_OFFSET;
        bytes[start..start + std::mem::size_of::<u32>()].copy_from_slice(&id.to_le_bytes());
    }

    pub(crate) fn object_id_raw(&self, position: usize) -> u32 {
        self.object_ids[position]
    }

    pub(crate) fn object_id(&self, position: usize) -> u64 {
        u64::from(self.object_ids[position])
    }

    pub fn get(&self, position: usize) -> (SceneObject, bool) {
        self.placements[position].expect("live instance")
    }

    pub fn has_foliage(&self) -> bool {
        self.placements
            .iter()
            .flatten()
            .any(|(object, _)| object.foliage_wind_shape().is_some())
    }

    pub fn remove(&mut self, position: usize) {
        if let Some((object, _)) = self.placements[position] {
            self.banded -= usize::from(object.fade().is_some());
        }
        self.placements[position] = None;
        self.update_draw_flags(position, 0);
        self.edited();
        self.bounds.get_mut().invalidate(position);
        self.free.insert(position);
        self.dirty.remove(&position);
        self.history.remove(position);
    }

    #[cfg(test)]
    pub fn set_transform(&mut self, position: usize, transform: SceneTransform) {
        let (object, _) = self.get(position);
        self.set_object(position, object.with_transform(transform));
    }

    pub fn set_object(&mut self, position: usize, object: SceneObject) {
        let (previous, visible) = {
            let placement = self.placements[position].as_mut().expect("live instance");
            let previous = placement.0;
            placement.0 = object;
            (previous, placement.1)
        };
        let was = previous.fade().is_some();
        self.banded = self.banded + usize::from(object.fade().is_some()) - usize::from(was);
        self.update_draw_flags(position, placement_flags(&object, visible));
        self.edited();
        self.bounds.get_mut().invalidate(position);
        self.pack(position, Some(previous));
    }

    fn pack(&mut self, position: usize, previous: Option<SceneObject>) {
        let packed = pack_object(self.get(position).0);
        let bytes = &mut self.bytes[position * STRIDE..(position + 1) * STRIDE];
        if previous.is_some_and(|old| pack_object(old) != packed) {
            self.history.edit(position);
        }
        bytes.copy_from_slice(&packed);
        if self.declared_object_ids {
            self.write_object_id(position);
        }
        self.dirty.insert(position);
    }

    pub fn set_visible(&mut self, position: usize, visible: bool) {
        let object = self.get(position).0;
        self.placements[position].as_mut().expect("live instance").1 = visible;
        self.update_draw_flags(position, placement_flags(&object, visible));
        self.edited();
    }

    /// Counts this batch's changes, past and future, in the scene's `totals` as well.
    pub fn count_in(&mut self, totals: &Totals) {
        totals.edits.add(self.edits);
        totals.content.add(self.content);
        self.history.count_in(&totals.history);
        self.totals = totals.clone();
    }

    /// Drops the cached bounds of `position`, whose pose now reaches elsewhere, and counts it
    /// as an edit so a cached view selection is not reused.
    pub(super) fn invalidate_pose_bounds(&mut self, position: usize) {
        self.bounds.get_mut().invalidate(position);
        self.edited();
    }

    fn edited(&mut self) {
        self.edits += 1;
        self.totals.edits.add(1);
    }

    fn staged_content(&mut self) {
        self.content += 1;
        self.totals.content.add(1);
    }

    /// Whether some placement of the batch fades by a band of its own, so that fragments of its
    /// draws can be dropped by distance.
    pub fn has_fade_band(&self) -> bool {
        self.banded != 0
    }

    pub fn edits(&self) -> u64 {
        self.edits
    }

    pub fn content(&self) -> u64 {
        self.content
    }

    /// Rises with every change to the history that `ready_for` reads.
    pub fn history_version(&self) -> u64 {
        self.history.version()
    }

    /// Drops every slot's cached bounds after the batch's mesh changed, and counts it as an
    /// edit so a cached view selection is not reused.
    pub fn forget_bounds(&mut self) {
        *self.bounds.get_mut() = SlotBounds::default();
        self.edited();
    }

    /// Scans all allocated slots, excluding removed slots from selection and
    /// statistics while retaining their storage for reuse.
    pub fn placements(&self) -> impl Iterator<Item = (usize, SceneObject, bool)> + '_ {
        self.placements
            .iter()
            .enumerate()
            .filter_map(|(slot, value)| value.map(|(object, visible)| (slot, object, visible)))
    }

    /// Every allocated slot; removed ones are `None`.
    pub fn slots(&self) -> &[Option<(SceneObject, bool)>] {
        &self.placements
    }

    /// Physical readiness is independent of work still owed to a visible colour frame.
    pub fn ready_for(&self, owner: Option<&Publications>) -> bool {
        if self.bytes.is_empty() {
            return true;
        }
        let in_frame = owner.is_some_and(|owner| {
            self.encoded.as_ref().is_some_and(|(encoded, edits)| {
                encoded.same_transaction(owner)
                    && *edits == self.edits
                    && owner.status() == TransactionStatus::Preparing
            })
        });
        (in_frame
            || (self.buffer_valid.load()
                && !self
                    .dirty
                    .iter()
                    .any(|slot| self.slot_pending(*slot, owner))))
            && self
                .history
                .ready(&self.bytes, in_frame, self.previous.is_some())
    }

    pub fn has_instances(&self) -> bool {
        self.occupied() != 0
    }

    pub fn occupied(&self) -> usize {
        self.placements.len() - self.free.len()
    }

    /// Whether `ready_for` is true for every owner and whatever a transaction has staged: the
    /// batch holds no bytes, or its buffer is current, no slot waits for upload and the history
    /// has nothing pending.
    pub fn is_idle(&self) -> bool {
        self.bytes.is_empty()
            || (self.dirty.is_empty() && self.buffer_valid.load() && !self.history.has_pending())
    }

    /// Whether the buffers hold every slot, the previous-transform buffer too when it is kept and
    /// the skin stream when the batch has one, so `grow` has nothing to make.
    fn buffers_fit(&self, track_previous: bool) -> bool {
        let size = self.bytes.len() as u64;
        let fits = |buffer: &Option<Tracked<wgpu::Buffer>>| {
            buffer.as_deref().is_some_and(|b| b.size() >= size)
        };
        fits(&self.buffer)
            && (!track_previous || fits(&self.previous))
            && self.skin.as_ref().is_none_or(SkinStream::fits)
    }

    /// Whether a flush would find nothing to write, copy or allocate: no slot is
    /// waiting for upload, the buffers are current and hold every slot, and the history has
    /// nothing pending.
    pub(super) fn is_settled(&self, track_previous: bool) -> bool {
        self.dirty.is_empty()
            && self.buffer_valid.load()
            && !self.history.has_pending()
            && self.buffers_fit(track_previous || self.previous.is_some())
    }

    /// Whether a gather can read this batch: its instance buffer exists, its previous-transform
    /// buffer when `previous`, and its skin buffer when it has a skin stream.
    pub fn is_flushed(&self, previous: bool) -> bool {
        self.buffer.is_some()
            && (!previous || self.previous.is_some())
            && self
                .skin
                .as_ref()
                .is_none_or(|stream| stream.buffer.is_some())
    }

    /// Keeps copies needed by this encoder and edits still owed if its transaction cancels.
    fn prune_published(&mut self, owner: &Publications) {
        let pending: BTreeSet<usize> = self
            .dirty
            .iter()
            .copied()
            .filter(|position| {
                self.slot_pending(*position, Some(owner)) || self.slot_unpublished(*position)
            })
            .collect();
        self.dirty = pending;
    }

    fn pending_ranges_for(&self, owner: Option<&Publications>) -> Vec<Range<u32>> {
        ranges(
            self.dirty
                .iter()
                .copied()
                .filter(|position| self.slot_pending(*position, owner)),
        )
    }
}

pub(crate) fn byte_range(range: &Range<u32>) -> Range<usize> {
    usize::try_from(range.start).expect("instance index fits usize") * STRIDE
        ..usize::try_from(range.end).expect("instance index fits usize") * STRIDE
}

fn ranges(positions: impl Iterator<Item = usize>) -> Vec<Range<u32>> {
    let mut ranges: Vec<Range<u32>> = Vec::new();
    for position in positions {
        let position = u32::try_from(position).expect("instance count fits draw range");
        if let Some(last) = ranges.last_mut().filter(|last| last.end == position) {
            last.end += 1;
        } else {
            ranges.push(position..position + 1);
        }
    }
    ranges
}

pub(super) struct Growth {
    current: Option<Tracked<wgpu::Buffer>>,
    previous: Option<Tracked<wgpu::Buffer>>,
    skin: Option<Tracked<wgpu::Buffer>>,
}

pub(super) fn flush_installed(
    batch: &mut InstanceBatch,
    context: &mut worldrunner_render_post::PrepareContext<'_>,
    track_previous: bool,
    growth: Option<Growth>,
) -> (Vec<Range<u32>>, Option<super::history::Candidate>) {
    let owner = context.publications();
    batch.prune_published(&owner);
    let writes = batch.pending_ranges_for(Some(&owner));
    if let Some(growth) = growth {
        install_growth(batch, context, growth);
    }
    if batch.bytes.is_empty() {
        return (writes, None);
    }
    let track_previous = track_previous || batch.previous.is_some();
    let full = !batch.buffer_valid.load();
    if !full && writes.is_empty() && !batch.history.has_pending() {
        return (writes, None);
    }
    let ranges = if full {
        std::iter::once(0..u32::try_from(batch.bytes.len() / STRIDE).expect("instance count"))
            .collect()
    } else {
        writes.clone()
    };
    let candidate = batch
        .history
        .prepare(&batch.bytes, &batch.dirty, &context.publications());
    let previous = if track_previous {
        batch
            .history
            .previous_uploads(&candidate, &batch.bytes, full)
    } else {
        Vec::new()
    };
    if !ranges.is_empty() || !previous.is_empty() {
        stage_uploads(batch, context, &ranges, &previous);
    }
    if track_previous {
        let acknowledged = candidate.clone();
        crate::compositor::publication::stage(context, &batch.uploaded, move || {
            acknowledged.acknowledge_previous(full);
        });
    }
    batch.encoded = Some((context.publications(), batch.edits));
    (writes, (!candidate.is_empty()).then_some(candidate))
}

/// Physical content changes before the caller refreshes the mirror and gathers view records.
fn stage_uploads(
    batch: &mut InstanceBatch,
    context: &mut worldrunner_render_post::PrepareContext<'_>,
    ranges: &[Range<u32>],
    previous: &[(u64, Vec<u8>)],
) {
    batch.staged_content();
    if let Some(buffer) = batch.previous.as_deref() {
        for (start, bytes) in previous {
            context.upload_buffer(buffer, *start, bytes);
        }
    }
    let buffer = batch.buffer.as_deref().expect("allocated instance buffer");
    let chunks: Vec<_> = ranges
        .iter()
        .map(|range| {
            let range = byte_range(range);
            context.upload_buffer(buffer, range.start as u64, &batch.bytes[range.clone()]);
            (range.clone(), batch.bytes[range].to_vec())
        })
        .collect();
    let skin_published = batch
        .skin
        .as_ref()
        .map(|stream| stream.stage(context, ranges));
    batch
        .staged
        .record(&context.publications(), &chunks, batch.skin.as_ref());
    let uploaded = batch.uploaded.clone();
    let valid = batch.buffer_valid.clone();
    let changes = batch.history.changes();
    let length = batch.bytes.len();
    crate::compositor::publication::stage(context, &uploaded.clone(), move || {
        let mut uploaded = uploaded.write();
        uploaded.resize(length, 0);
        for (range, bytes) in chunks {
            uploaded[range].copy_from_slice(&bytes);
        }
        if let Some((uploaded, bytes)) = skin_published {
            *uploaded.write() = bytes;
        }
        valid.store(true);
        changes.record();
    });
}

pub(super) fn prepare_growth(
    batch: &InstanceBatch,
    device: &wgpu::Device,
    census: &MemoryCensus,
    track_previous: bool,
) -> Result<Option<Growth>, MemoryRefusal> {
    let size = batch.bytes.len() as u64;
    let track_previous = track_previous || batch.previous.is_some();
    if batch.bytes.is_empty() || batch.buffers_fit(track_previous) {
        return Ok(None);
    }
    let fits = |buffer: &Option<Tracked<wgpu::Buffer>>| {
        buffer
            .as_deref()
            .is_some_and(|buffer| buffer.size() >= size)
    };
    let current_fits = fits(&batch.buffer);
    let previous_fits = !track_previous || fits(&batch.previous);
    let capacity = size
        .checked_next_power_of_two()
        .expect("instance buffer size overflow");
    assert!(
        capacity <= device.limits().max_buffer_size,
        "instance buffer exceeds device limit"
    );
    let create = |label, capacity| {
        census.create_buffer(
            device,
            label,
            ResourceClass::Instance,
            &wgpu::BufferDescriptor {
                label: Some(label),
                size: capacity,
                usage: wgpu::BufferUsages::VERTEX
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            },
        )
    };
    Ok(Some(Growth {
        current: (!current_fits)
            .then(|| create("retained instances", capacity))
            .transpose()?,
        previous: (!previous_fits)
            .then(|| create("retained previous instances", capacity))
            .transpose()?,
        skin: batch
            .skin
            .as_ref()
            .filter(|stream| !stream.fits())
            .map(|_| create("retained skin instances", skin_capacity(capacity)))
            .transpose()?,
    }))
}

fn install_growth(
    batch: &mut InstanceBatch,
    context: &mut worldrunner_render_post::PrepareContext<'_>,
    growth: Growth,
) {
    if let Some(buffer) = growth.current {
        if let Some(old) = batch.buffer.as_deref() {
            context.copy_buffer(old, &buffer, old.size());
        }
        batch.buffer = Some(buffer);
    }
    if let Some(buffer) = growth.previous {
        batch.previous = Some(buffer);
    }
    if let (Some(stream), Some(buffer)) = (batch.skin.as_mut(), growth.skin) {
        stream.buffer = Some(buffer);
    }
    batch.buffer_valid.store(false);
    batch.staged_content();
}

/// Bytes of a skin stream buffer beside an instance buffer of `instance_capacity` bytes: the same
/// slot count at 16 bytes a slot instead of 80, rounded down to the copy alignment.
fn skin_capacity(instance_capacity: u64) -> u64 {
    let slots = instance_capacity / STRIDE as u64;
    (slots * crate::skinning::SKIN_INSTANCE_BYTES as u64).max(wgpu::COPY_BUFFER_ALIGNMENT)
}

#[cfg(test)]
#[path = "ready_memo_tests.rs"]
mod ready_memo_tests;
#[cfg(test)]
#[path = "totals_tests.rs"]
mod totals_tests;
#[cfg(test)]
#[path = "velocity_reset_cpu_tests.rs"]
mod velocity_reset_cpu_tests;

#[cfg(test)]
thread_local! {
    /// Slots whose draw flags this thread has derived, and chunks of slots it has selected.
    pub(crate) static ROW_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}
