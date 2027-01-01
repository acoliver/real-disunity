//! One storage buffer holding the instance records of every gathered batch.
//!
//! Each batch keeps its own vertex buffer, and a compute dispatch binds only a handful of
//! buffers, while a view selects from hundreds of batches. The mirror gives every gathered batch
//! a fixed record range in one buffer (and one more for previous transforms, and one for the skin
//! descriptors of skinned batches at the same record indices), so a single dispatch gathers a
//! whole view. A batch's range is copied again only when the batch's content
//! generation moved since the mirror copied it, so a moving view over unchanged placements
//! copies nothing into the mirror.
//!
//! Like the view buffers, the mirror is overwritten in place within a transaction, and what it
//! holds publishes with the transaction, so a cancelled frame leaves the committed state exact.
//!
//! The state is shared, never edited in place: a transaction that changes the layout or a range's
//! content builds its own copy, and one that changes nothing hands on the state it found. A
//! moving view therefore clones no layout and no content records.
//!
//! Its buffers count as instance bytes in the scene's memory census until the last state that
//! holds them (committed or in a transaction) drops.
use std::collections::BTreeMap;
use std::sync::Arc;

use wgpu::Buffer;
use worldrunner_render_gpu::census::{ResourceClass, Tracked};
use worldrunner_render_gpu::submission::Publications;
use worldrunner_render_post::PrepareContext;

use super::{SKIN_STRIDE, STRIDE};
use crate::instances::{Ascending, BatchKey, InstanceBatch, Instances};
use verified::Verified;

#[cfg(test)]
mod test_hooks;
mod verified;
#[cfg(test)]
pub(crate) use test_hooks::Snapshot;

/// The record range of one batch in the mirror.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Extent {
    pub base: u32,
    pub reserved: u32,
}

/// Where each gathered batch lives in the mirror. Ranges are handed out at the end; a batch
/// whose buffer outgrew its range moves to the end, and a full mirror is packed again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Layout {
    pub extents: BTreeMap<BatchKey, Extent>,
    pub end: u32,
    pub capacity: u32,
}

impl Layout {
    /// Gives `key` `reserved` records unless its range already holds that many.
    /// Returns false when the mirror has no room left for it.
    pub fn reserve(&mut self, key: BatchKey, reserved: u32) -> bool {
        if self.holds(key, reserved) {
            return true;
        }
        let Some(end) = self
            .end
            .checked_add(reserved)
            .filter(|end| *end <= self.capacity)
        else {
            return false;
        };
        self.extents.insert(
            key,
            Extent {
                base: self.end,
                reserved,
            },
        );
        self.end = end;
        true
    }

    /// Whether `key`'s range already holds `reserved` records.
    fn holds(&self, key: BatchKey, reserved: u32) -> bool {
        self.extents
            .get(&key)
            .is_some_and(|extent| extent.reserved >= reserved)
    }

    /// Packs `batches` from record zero in key order into the next power of two of their total.
    pub fn packed(batches: &BTreeMap<BatchKey, u32>) -> Self {
        let total: u64 = batches.values().map(|reserved| u64::from(*reserved)).sum();
        let capacity = total
            .checked_next_power_of_two()
            .and_then(|capacity| u32::try_from(capacity).ok())
            .expect("gather mirror records fit u32");
        let mut layout = Self {
            capacity,
            ..Self::default()
        };
        for (&key, &reserved) in batches {
            assert!(layout.reserve(key, reserved), "packed layout fits");
        }
        layout
    }

    /// The first record of `key`'s range, found by a search.
    pub fn base(&self, key: BatchKey) -> u32 {
        self.extents[&key].base
    }

    /// Looks up the bases of `wanted` batches asked for in ascending key order.
    pub fn bases(&self, wanted: usize) -> Bases<'_> {
        Bases(Ascending::new(&self.extents, wanted))
    }
}

/// The bases of a layout's ranges for keys in ascending order, one walk along the layout for a
/// view that names many of its batches.
pub(super) struct Bases<'a>(Ascending<'a, Extent>);

impl Bases<'_> {
    /// The first record of `key`'s range, which is not below any key asked for before.
    pub fn base(&mut self, key: BatchKey) -> u32 {
        self.0
            .get(&key)
            .expect("the mirror holds every gathered batch")
            .base
    }
}

/// The batch content generation a mirror range holds, and whether it holds previous transforms
/// and skin descriptors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    content: u64,
    previous: bool,
    skin: bool,
}

/// Which halves beside the current records a gather reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Halves {
    pub previous: bool,
    /// The skin descriptors of skinned batches; set while the scene has skinned batches.
    pub skin: bool,
}

/// The mirror buffers; `previous` exists once a gather needed previous transforms, and `skin`
/// once a gather needed skin descriptors.
#[derive(Clone, Debug)]
pub(super) struct Buffers {
    pub current: Arc<Tracked<Buffer>>,
    pub previous: Option<Arc<Tracked<Buffer>>>,
    /// One 16-byte descriptor per record, at the record's index.
    pub skin: Option<Arc<Tracked<Buffer>>>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct State {
    pub layout: Layout,
    pub buffers: Option<Buffers>,
    held: BTreeMap<BatchKey, Held>,
    /// The batches this state was last found to hold at their current content.
    verified: Verified,
}

impl State {
    /// The record of what copying `batch` into its range would leave there, or `None` when the
    /// range already holds the batch's current content.
    fn stale(held: Option<&Held>, batch: &InstanceBatch, halves: Halves) -> Option<Held> {
        let wanted = Held {
            content: batch.content(),
            previous: halves.previous,
            skin: halves.skin && batch.skin.is_some(),
        };
        let current = held.is_some_and(|held| {
            held.content == wanted.content
                && (held.previous || !wanted.previous)
                && (held.skin || !wanted.skin)
        });
        (!current).then_some(wanted)
    }
}

/// Committed and in-transaction mirror state, like a view's compaction. A state is replaced,
/// never edited, once it is committed or staged for publication.
#[derive(Debug, Default)]
pub(super) struct Mirror {
    pub committed: Arc<parking_lot::RwLock<Arc<State>>>,
    drawing: parking_lot::RwLock<Option<(Publications, Arc<State>)>>,
    /// How many times `prepare` checked batch ranges one by one.
    #[cfg(test)]
    scans: crossbeam_utils::atomic::AtomicCell<usize>,
    /// How many batch ranges those checks started from: the keys the state was not known to hold.
    #[cfg(test)]
    checked: crossbeam_utils::atomic::AtomicCell<usize>,
}

/// A mirror state with a range for every key of one gather, before any copy is staged.
#[derive(Debug)]
pub(super) struct LaidOut {
    pub state: Arc<State>,
    /// The gather's keys whose content the state is not known to hold.
    unchecked: Vec<BatchKey>,
    halves: Halves,
    generation: u64,
}

/// Records a batch's buffer can hold.
fn reserved(buffer: &Buffer) -> u32 {
    u32::try_from(buffer.size() / STRIDE).expect("instance batch records fit u32")
}

impl Mirror {
    fn state_in(&self, transaction: &Publications) -> Arc<State> {
        self.drawing
            .read()
            .as_ref()
            .filter(|(owner, _)| owner.same_transaction(transaction))
            .map_or_else(
                || Arc::clone(&self.committed.read()),
                |(_, state)| Arc::clone(state),
            )
    }

    /// Finds or makes a range for each of `keys`, which the caller lists in ascending order.
    /// Stages and publishes nothing, so a caller may drop the result; [`Self::refresh`] does
    /// both. `None` when the census refuses a larger mirror. Every key must name a batch with a
    /// flushed buffer, with a previous buffer when `halves.previous`, and with a flushed skin
    /// stream when the batch is skinned.
    /// `generation` is `instances.content_generation()`. A state that already passed these keys at
    /// that generation is returned without checking any batch, and one that passed all but a few
    /// of them is checked for those few.
    pub fn lay_out(
        &self,
        context: &PrepareContext<'_>,
        instances: &Instances,
        keys: &[BatchKey],
        halves: Halves,
        generation: u64,
    ) -> Option<LaidOut> {
        debug_assert_eq!(generation, instances.content_generation());
        let found = self.state_in(&context.publications());
        let unremembered = found.verified.missing(generation, halves, keys);
        let (state, unchecked) = if unremembered.is_empty() {
            (found, unremembered)
        } else {
            #[cfg(test)]
            {
                self.scans.store(self.scans.load() + 1);
                self.checked.store(self.checked.load() + unremembered.len());
            }
            let device = context.device();
            let state = Self::laid_out(device, found, instances, keys, &unremembered, halves)?;
            let unchecked = state.verified.missing(generation, halves, keys);
            (state, unchecked)
        };
        Some(LaidOut {
            state,
            unchecked,
            halves,
            generation,
        })
    }

    /// Stages the copies that bring `laid` up to its batches' content, publishes it with
    /// `context`'s transaction and returns the state the gather reads.
    pub fn refresh(
        &self,
        context: &mut PrepareContext<'_>,
        instances: &Instances,
        laid: LaidOut,
    ) -> Arc<State> {
        let state = if laid.unchecked.is_empty() {
            laid.state
        } else {
            Self::brought_up_to_date(context, instances, laid)
        };
        let owner = context.publications();
        *self.drawing.write() = Some((owner, Arc::clone(&state)));
        let committed = self.committed.clone();
        let published = Arc::clone(&state);
        crate::compositor::publication::stage(context, &committed.clone(), move || {
            *committed.write() = published;
        });
        state
    }

    /// The state of `laid` with the ranges of its unchecked keys copied up to their batches'
    /// content.
    fn brought_up_to_date(
        context: &mut PrepareContext<'_>,
        instances: &Instances,
        laid: LaidOut,
    ) -> Arc<State> {
        let LaidOut {
            mut state,
            unchecked,
            halves,
            generation,
        } = laid;
        let outdated: Vec<(BatchKey, &InstanceBatch, Held)> = {
            let mut batches = Ascending::new(&instances.batches, unchecked.len());
            let mut held = Ascending::new(&state.held, unchecked.len());
            unchecked
                .iter()
                .filter_map(|key| {
                    let batch = batches.get(key).expect("a selected batch exists");
                    State::stale(held.get(key), batch, halves).map(|wanted| (*key, batch, wanted))
                })
                .collect()
        };
        for (key, batch, wanted) in outdated {
            // The state is shared with the committed one and with earlier publications, so
            // the first edit of a transaction copies it.
            let editable = Arc::make_mut(&mut state);
            Self::copy_batch(context, editable, key, batch, wanted);
        }
        state.verified.remember(generation, halves, &unchecked);
        state
    }

    /// `state` when its ranges already hold `unremembered`, otherwise a copy with them appended
    /// or, when the mirror is full or lacks a half, a packed relayout in new buffers. `None` when
    /// the census refuses those buffers.
    fn laid_out(
        device: &wgpu::Device,
        state: Arc<State>,
        instances: &Instances,
        keys: &[BatchKey],
        unremembered: &[BatchKey],
        halves: Halves,
    ) -> Option<Arc<State>> {
        let batches = &instances.batches;
        let halves_exist = state.buffers.as_ref().is_some_and(|buffers| {
            (!halves.previous || buffers.previous.is_some())
                && (!halves.skin || buffers.skin.is_some())
        });
        let outgrown: Vec<(BatchKey, u32)> = {
            let mut sources = Ascending::new(batches, unremembered.len());
            let mut extents = Ascending::new(&state.layout.extents, unremembered.len());
            unremembered
                .iter()
                .filter_map(|key| {
                    let buffer = sources
                        .get(key)
                        .and_then(|batch| batch.buffer.as_deref())
                        .expect("flushed instance buffer");
                    let records = reserved(buffer);
                    let holds = extents
                        .get(key)
                        .is_some_and(|extent| extent.reserved >= records);
                    (!holds).then_some((*key, records))
                })
                .collect()
        };
        if halves_exist && outgrown.is_empty() {
            return Some(state);
        }
        let needed: u64 = outgrown
            .iter()
            .map(|&(_, records)| u64::from(records))
            .sum();
        let room = u64::from(state.layout.capacity - state.layout.end);
        if !halves_exist || needed > room {
            return Self::allocate(device, &state, instances, keys, halves).map(Arc::new);
        }
        let mut state = state;
        let editable = Arc::make_mut(&mut state);
        for (key, records) in outgrown {
            // A batch that moved to the end holds nothing at its new range yet.
            if editable.layout.extents.contains_key(&key) {
                editable.held.remove(&key);
                editable.verified.forget(key);
            }
            assert!(
                editable.layout.reserve(key, records),
                "the room was checked"
            );
        }
        Some(state)
    }

    /// A packed layout of every batch the mirror held and `keys`, in new buffers that hold
    /// nothing yet. A replaced buffer is never an in-place copy target. `None` when the census
    /// refuses one of them.
    fn allocate(
        device: &wgpu::Device,
        state: &State,
        instances: &Instances,
        keys: &[BatchKey],
        halves: Halves,
    ) -> Option<State> {
        let batches = &instances.batches;
        let sizes: BTreeMap<BatchKey, u32> = state
            .layout
            .extents
            .keys()
            .chain(keys)
            .map(|&key| (key, reserved(flushed(batches, key))))
            .collect();
        let layout = Layout::packed(&sizes);
        let bytes = u64::from(layout.capacity) * STRIDE;
        let limits = device.limits();
        assert!(
            bytes <= limits.max_buffer_size && bytes <= limits.max_storage_buffer_binding_size,
            "gather mirror of {bytes} bytes exceeds the device's storage buffer limits"
        );
        let create = |label, size| {
            instances
                .census
                .create_buffer(
                    device,
                    label,
                    ResourceClass::Instance,
                    &wgpu::BufferDescriptor {
                        label: Some(label),
                        size,
                        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    },
                )
                .ok()
                .map(Arc::new)
        };
        let kept = |half: fn(&Buffers) -> bool| state.buffers.as_ref().is_some_and(half);
        let previous = halves.previous || kept(|buffers| buffers.previous.is_some());
        let skin = halves.skin || kept(|buffers| buffers.skin.is_some());
        let skin_bytes =
            (u64::from(layout.capacity) * SKIN_STRIDE).max(wgpu::COPY_BUFFER_ALIGNMENT);
        let current = create("gather mirror", bytes)?;
        let previous = if previous {
            Some(create("gather previous mirror", bytes)?)
        } else {
            None
        };
        let skin = if skin {
            Some(create("gather skin mirror", skin_bytes)?)
        } else {
            None
        };
        Some(State {
            layout,
            buffers: Some(Buffers {
                current,
                previous,
                skin,
            }),
            held: BTreeMap::new(),
            verified: Verified::default(),
        })
    }

    /// Copies a batch into its range, which [`State::stale`] found to lack `held`.
    fn copy_batch(
        context: &mut PrepareContext<'_>,
        state: &mut State,
        key: BatchKey,
        batch: &InstanceBatch,
        held: Held,
    ) {
        let (previous, skin) = (held.previous, held.skin);
        let buffers = state.buffers.as_ref().expect("allocated gather mirror");
        let base = u64::from(state.layout.base(key)) * STRIDE;
        let current = batch.buffer.as_deref().expect("flushed instance buffer");
        let records = (batch.bytes.len() as u64 / STRIDE).min(u64::from(reserved(current)));
        context.copy_buffer_region(current, 0, &buffers.current, base, records * STRIDE);
        if previous {
            let source = batch.previous.as_deref().expect("flushed previous buffer");
            let target: &Buffer = buffers
                .previous
                .as_deref()
                .expect("allocated previous mirror");
            let records = records.min(u64::from(reserved(source)));
            context.copy_buffer_region(source, 0, target, base, records * STRIDE);
        }
        if skin {
            let stream = batch
                .skin
                .as_ref()
                .expect("a skinned batch has a skin stream");
            let source = stream.buffer.as_deref().expect("flushed skin stream");
            let target: &Buffer = buffers.skin.as_deref().expect("allocated skin mirror");
            // The stream holds the same slots as the instance buffer, a descriptor each.
            let records = records.min(source.size() / SKIN_STRIDE);
            let base = u64::from(state.layout.base(key)) * SKIN_STRIDE;
            context.copy_buffer_region(source, 0, target, base, records * SKIN_STRIDE);
        }
        state.held.insert(key, held);
    }
}

fn flushed(batches: &BTreeMap<BatchKey, InstanceBatch>, key: BatchKey) -> &Buffer {
    batches[&key]
        .buffer
        .as_deref()
        .expect("flushed instance buffer")
}
