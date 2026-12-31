//! Optional pass-boundary queries. Collection never polls or waits for the GPU.
//!
//! A sampled frame's timestamps are resolved by a later submission of the frame's own
//! authority, made once the sampled submission has completed. Metal resolves incomplete or stale
//! samples when the resolve shares the sampled submission (issue 9f99236ea41c).
use std::sync::mpsc;
use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass, Tracked};
use worldrunner_render_gpu::submission::SubmissionAuthority;

/// Timing slots, one per frame whose timestamps are not yet read back. A sampled frame holds its
/// slot until its resolve has completed and been read. On a GPU-bound host up to
/// [`MAX_FRAMES_IN_FLIGHT`](worldrunner_render_gpu::flight::MAX_FRAMES_IN_FLIGHT) later frames
/// begin before the frame completes (admission waits for the oldest frame in flight), and its
/// resolve, a later submission, completes behind up to as many frames already on the queue. The
/// last slot is for the frame that begins before the take that reads the resolve.
pub const TIMING_RING_SIZE: usize = 2 * worldrunner_render_gpu::flight::MAX_FRAMES_IN_FLIGHT + 1;
/// [`TIMING_RING_SIZE`] as the count type of the allocation report.
pub(crate) const TIMING_SLOTS: u32 = 7;
const _: () = assert!(TIMING_SLOTS as usize == TIMING_RING_SIZE);
pub(crate) const MAX_PASSES: u32 = 1024;
pub(crate) const BUFFER_BYTES: u64 = MAX_PASSES as u64 * 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimingMode {
    #[default]
    Disabled,
    Optional,
    Required,
}
impl TimingMode {
    /// Apply before requesting the device. Pass boundaries need no inside-pass feature.
    pub const fn features(self) -> wgpu::Features {
        match self {
            Self::Disabled => wgpu::Features::empty(),
            Self::Optional | Self::Required => wgpu::Features::TIMESTAMP_QUERY,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimingSupport {
    Disabled,
    Unsupported,
    Supported,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassId {
    Geometry(crate::PassEntry),
    Resolve,
    Stage(StageId),
    Operation(crate::contracts::RasterId),
}
/// Provider-declared identity, independent of schedule position or target size.
/// Repeated operations use their logical level, not their execution index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StageId {
    pub name: &'static str,
    pub level: u32,
}
impl StageId {
    pub const fn new(name: &'static str, level: u32) -> Self {
        Self { name, level }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct PassTiming {
    pub pass_id: PassId,
    /// None for all-zero or reversed counters. Equal nonzero counters yield zero
    /// nanoseconds because the interval can be shorter than timer resolution.
    pub duration_ns: Option<f64>,
    /// The part of this pass's span that no earlier pass of the frame already covers, in
    /// recording order: `max(0, end - max(begin, latest_end))`, where `latest_end` is the
    /// latest end among the earlier passes with a usable counter pair. None exactly when
    /// `duration_ns` is None, and such a pass does not move `latest_end`.
    ///
    /// On a tile renderer a pass's start can be sampled long before its fragment work runs, so
    /// the `duration_ns` spans of different passes can overlap. The exclusive times of a frame
    /// do not: they sum to the time from the first begin to the last end minus the gaps
    /// between passes, so they can be added up ([`FrameTiming::exclusive_total_ns`]).
    pub exclusive_ns: Option<f64>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct FrameTiming {
    pub frame_id: u64,
    pub passes: Vec<PassTiming>,
}
impl FrameTiming {
    /// Sum of the exclusive times of the passes that have one. Unlike the sum of
    /// `duration_ns`, it does not count overlapped time twice.
    pub fn exclusive_total_ns(&self) -> f64 {
        self.passes
            .iter()
            .filter_map(|pass| pass.exclusive_ns)
            .sum()
    }
}
#[derive(Debug, thiserror::Error)]
pub enum TimingError {
    #[error("required timestamp-query capability was not enabled on the device")]
    Unsupported,
    #[error("timestamp readback failed: {0}")]
    Map(#[from] wgpu::BufferAsyncError),
    #[error("timestamp mapped range unavailable: {0}")]
    Range(#[from] wgpu::MapRangeError),
    #[error("timestamp callback disconnected")]
    Callback,
    #[error("timestamp resolve was not submitted: {0}")]
    Submit(worldrunner_render_gpu::submission::SubmitError),
    #[error(transparent)]
    Memory(#[from] worldrunner_render_gpu::census::MemoryRefusal),
}

type PendingMap = mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>;

struct Slot {
    queries: Tracked<wgpu::QuerySet>,
    resolve: Tracked<wgpu::Buffer>,
    readback: Tracked<wgpu::Buffer>,
    /// Mapped on the submission of a frame recorded outside a transaction, so its resolve waits
    /// for that frame's own submission to complete.
    marker: Tracked<wgpu::Buffer>,
    transaction: Option<worldrunner_render_gpu::submission::Publications>,
    /// Timestamps the sampled frame wrote that are not yet resolved.
    sampled: Option<Sampled>,
    pending: Option<PendingMap>,
    frame_id: u64,
    sequence: u64,
    passes: Vec<PassId>,
}
impl Slot {
    fn new(device: &wgpu::Device, census: &MemoryCensus) -> Result<Self, TimingError> {
        let buffer = |label, usage, size| {
            census.create_buffer(
                device,
                label,
                ResourceClass::Staging,
                &wgpu::BufferDescriptor {
                    label: Some(label),
                    size,
                    usage,
                    mapped_at_creation: false,
                },
            )
        };
        Ok(Self {
            queries: census.create_query_set(
                device,
                "frame timestamps",
                &wgpu::QuerySetDescriptor {
                    label: Some("frame timestamps"),
                    ty: wgpu::QueryType::Timestamp,
                    count: MAX_PASSES * 2,
                },
            )?,
            resolve: buffer(
                "timestamp resolve",
                wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                BUFFER_BYTES,
            )?,
            readback: buffer(
                "timestamp readback",
                wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                BUFFER_BYTES,
            )?,
            marker: buffer(
                "timestamp submission marker",
                wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                wgpu::MAP_ALIGNMENT,
            )?,
            transaction: None,
            sampled: None,
            pending: None,
            frame_id: 0,
            sequence: 0,
            passes: Vec::new(),
        })
    }
}

/// A closed frame's timestamps awaiting their resolve: how many, and what has to complete first.
struct Sampled {
    count: u32,
    gate: Option<Gate>,
}

/// What a sampled frame's resolve waits for, fixed when the frame is first seen submitted.
enum Gate {
    /// The frame's authority completing this serial, its submitted serial at that moment.
    Serial(worldrunner_render_gpu::submission::SubmissionAuthority, u64),
    /// For a frame recorded outside a transaction, which has no authority: the slot's marker,
    /// mapped when the frame's own submission completes.
    Marker(std::sync::Arc<std::sync::atomic::AtomicBool>),
}
impl Gate {
    fn open(&self) -> bool {
        match self {
            Self::Serial(authority, serial) => authority.completed_serial() >= *serial,
            Self::Marker(done) => done.load(std::sync::atomic::Ordering::Acquire),
        }
    }
}

pub(crate) struct Stamp {
    queries: wgpu::QuerySet,
    begin: u32,
}
impl Stamp {
    pub fn render(&self) -> wgpu::RenderPassTimestampWrites<'_> {
        wgpu::RenderPassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(self.begin),
            end_of_pass_write_index: Some(self.begin + 1),
        }
    }
    pub fn compute(&self) -> wgpu::ComputePassTimestampWrites<'_> {
        wgpu::ComputePassTimestampWrites {
            query_set: &self.queries,
            beginning_of_pass_write_index: Some(self.begin),
            end_of_pass_write_index: Some(self.begin + 1),
        }
    }
}

/// [`TIMING_RING_SIZE`] unread frames are retained, enough for a GPU-bound host with the most
/// frames in flight to time every frame. When full, new timing samples are declined, not rendering. Frames exceeding 1024 passes are dropped whole with the same counter.
/// All-zero and reversed query pairs retain their IDs but have no duration and
/// increment `unavailable_passes`. Counter width is not exposed by wgpu,
/// so wrap cannot be resolved portably. Valid pairs require end >= begin, at least
/// one nonzero counter and an interval shorter than one hardware counter cycle.
/// Equal nonzero counters report zero duration, allowing timer-resolution limits.
/// Begin/finish must bracket one submitted encoder; successfully encoded frames
/// must be submitted in preparation order, just like resident feature uploads.
pub struct PassTimer {
    device: wgpu::Device,
    /// Submits the resolves of frames recorded outside a transaction, which have no authority of
    /// their own. It is the timer's alone, so its exclusion never holds back another authority's
    /// frames, and every submission the timer makes still goes through an authority.
    untransacted: worldrunner_render_gpu::submission::SubmissionAuthority,
    support: TimingSupport,
    slots: Vec<Slot>,
    active: Option<usize>,
    /// Each admitted pass reserves a pair of consecutive timestamp indices.
    next_query: u32,
    overflow: bool,
    sequence: u64,
    dropped: u64,
    unavailable: u64,
    period_ns: f64,
}
impl PassTimer {
    pub fn new(
        device: &wgpu::Device,
        writer: &SubmissionAuthority,
        mode: TimingMode,
    ) -> Result<Self, TimingError> {
        let available = device.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let support = match (mode, available) {
            (TimingMode::Disabled, _) => TimingSupport::Disabled,
            (TimingMode::Required, false) => return Err(TimingError::Unsupported),
            (TimingMode::Optional, false) => TimingSupport::Unsupported,
            (_, true) => TimingSupport::Supported,
        };
        Ok(Self {
            device: device.clone(),
            untransacted: writer.clone(),
            support,
            slots: if support == TimingSupport::Supported {
                (0..TIMING_RING_SIZE)
                    .map(|_| Slot::new(device, writer.census()))
                    .collect::<Result<_, _>>()?
            } else {
                Vec::new()
            },
            active: None,
            next_query: 0,
            overflow: false,
            sequence: 0,
            dropped: 0,
            unavailable: 0,
            period_ns: f64::from(writer.timestamp_period()),
        })
    }
    pub const fn support(&self) -> TimingSupport {
        self.support
    }
    pub const fn dropped_frames(&self) -> u64 {
        self.dropped
    }
    pub const fn unavailable_passes(&self) -> u64 {
        self.unavailable
    }
    fn discard_cancelled(&mut self) {
        use worldrunner_render_gpu::submission::TransactionStatus;
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot
                .transaction
                .as_ref()
                .is_some_and(|owner| owner.status() == TransactionStatus::Cancelled)
            {
                slot.sampled = None;
                slot.pending = None;
                slot.passes.clear();
                slot.transaction = None;
                if self.active == Some(index) {
                    self.active = None;
                }
            }
        }
    }
    pub fn begin_frame(&mut self, frame_id: u64) {
        self.discard_cancelled();
        assert!(
            self.active.is_none(),
            "finish timing before beginning another frame"
        );
        if self.support != TimingSupport::Supported {
            return;
        }
        self.active = self
            .slots
            .iter()
            .position(|slot| slot.pending.is_none() && slot.sampled.is_none());
        self.next_query = 0;
        self.overflow = false;
        if let Some(index) = self.active {
            let slot = &mut self.slots[index];
            slot.transaction = worldrunner_render_gpu::submission::Publications::current();
            slot.frame_id = frame_id;
            slot.sequence = self.sequence;
            slot.passes.clear();
            self.sequence += 1;
        } else {
            self.dropped += 1;
        }
    }
    /// An admitted sample remains active after overflow until `finish_frame` accounts for it.
    pub(crate) const fn is_active(&self) -> bool {
        self.active.is_some()
    }
    pub(crate) fn stamp(&mut self, pass_id: PassId) -> Option<Stamp> {
        let slot = &mut self.slots[self.active?];
        let begin = self.next_query;
        if begin == MAX_PASSES * 2 {
            self.overflow = true;
            return None;
        }
        slot.passes.push(pass_id);
        self.next_query += 2;
        Some(Stamp {
            queries: slot.queries.resource(),
            begin,
        })
    }
    /// Closes the frame's timestamps. Nothing is recorded into `encoder`: the resolve is a later
    /// submission that [`take_ready`](Self::take_ready) makes once this frame has completed.
    pub fn finish_frame(&mut self, encoder: &mut wgpu::CommandEncoder) {
        let Some(index) = self.active.take() else {
            return;
        };
        let slot = &mut self.slots[index];
        if self.overflow {
            self.dropped += 1;
            return;
        }
        if slot.passes.is_empty() {
            return;
        }
        let count = self.next_query;
        let gate = slot.transaction.is_none().then(|| {
            let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let signal = done.clone();
            encoder.map_buffer_on_submit(&slot.marker, wgpu::MapMode::Read, .., move |_| {
                signal.store(true, std::sync::atomic::Ordering::Release);
            });
            Gate::Marker(done)
        });
        slot.sampled = Some(Sampled { count, gate });
    }
    /// Resolves, copies and maps each sampled frame whose submission has completed, in a
    /// submission of its own through the frame's authority. A frame that has not completed, or an
    /// authority busy preparing another frame, is tried again at the next call.
    ///
    /// # Errors
    /// Fails when the authority refuses the resolve for any reason other than another frame being
    /// prepared. That frame's timing is dropped and its slot released.
    fn resolve_completed(&mut self) -> Result<(), TimingError> {
        use worldrunner_render_gpu::submission::TransactionStatus;
        for slot in &mut self.slots {
            let Some(sampled) = slot.sampled.as_mut() else {
                continue;
            };
            let owner = match &slot.transaction {
                Some(owner) if owner.status() != TransactionStatus::Submitted => continue,
                Some(owner) => owner.authority().clone(),
                None => self.untransacted.clone(),
            };
            let count = sampled.count;
            // A frame outside a transaction already has its marker gate from finish_frame.
            let gate = sampled
                .gate
                .get_or_insert_with(|| Gate::Serial(owner.clone(), owner.submitted_serial()));
            if !gate.open() {
                continue;
            }
            if matches!(gate, Gate::Marker(_)) {
                slot.marker.unmap();
            }
            match submit_sampled_resolve(&self.device, slot, count, &owner) {
                Ok(Some(receive)) => {
                    slot.sampled = None;
                    slot.pending = Some(receive);
                }
                Ok(None) => {}
                Err(error) => {
                    slot.sampled = None;
                    slot.passes.clear();
                    slot.transaction = None;
                    return Err(TimingError::Submit(error));
                }
            }
        }
        Ok(())
    }
    /// Nonblocking. The host drives progress with its normal device polling.
    /// Results preserve encoding order, including when callbacks finish out of order.
    pub fn take_ready(&mut self) -> Result<Vec<FrameTiming>, TimingError> {
        self.discard_cancelled();
        self.resolve_completed()?;
        let mut ordered: Vec<_> = self
            .slots
            .iter_mut()
            .filter(|slot| {
                (slot.pending.is_some() || slot.sampled.is_some())
                    && slot.transaction.as_ref().is_none_or(|owner| {
                        owner.status()
                            == worldrunner_render_gpu::submission::TransactionStatus::Submitted
                    })
            })
            .collect();
        ordered.sort_by_key(|slot| slot.sequence);
        let mut results = Vec::new();
        for slot in ordered {
            let Some(pairs) = ready_pairs(slot)? else {
                break;
            };
            let passes = pass_timings(&pairs, self.period_ns);
            self.unavailable += passes
                .iter()
                .filter(|pass| pass.duration_ns.is_none())
                .count() as u64;
            results.push(FrameTiming {
                frame_id: slot.frame_id,
                passes,
            });
        }
        Ok(results)
    }
}
fn submit_sampled_resolve(
    device: &wgpu::Device,
    slot: &Slot,
    count: u32,
    owner: &SubmissionAuthority,
) -> Result<Option<PendingMap>, worldrunner_render_gpu::submission::SubmitError> {
    let bytes = u64::from(count) * 8;
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("timestamp resolve"),
    });
    encoder.resolve_query_set(&slot.queries, 0..count, &slot.resolve, 0);
    encoder.copy_buffer_to_buffer(&slot.resolve, 0, &slot.readback, 0, bytes);
    let (send, receive) = mpsc::sync_channel(1);
    encoder.map_buffer_on_submit(
        &slot.readback,
        wgpu::MapMode::Read,
        0..bytes,
        move |result| {
            let _ = send.send(result);
        },
    );
    match owner.submit_commands([encoder.finish()]) {
        Ok(_) => Ok(Some(receive)),
        Err(worldrunner_render_gpu::submission::SubmitError::Busy(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// A pass with its begin and end timestamps, in ticks.
type PassTicks = (PassId, u64, u64);

fn ready_pairs(slot: &mut Slot) -> Result<Option<Vec<PassTicks>>, TimingError> {
    let Some(pending) = slot.pending.as_ref() else {
        return Ok(None);
    };
    match pending.try_recv() {
        Err(mpsc::TryRecvError::Empty) => return Ok(None),
        Err(mpsc::TryRecvError::Disconnected) => return Err(TimingError::Callback),
        Ok(result) => {
            slot.pending = None;
            result?;
        }
    }
    let bytes = match slot
        .readback
        .slice(..slot.passes.len() as u64 * 16)
        .get_mapped_range()
    {
        Ok(bytes) => bytes,
        Err(error) => {
            slot.readback.unmap();
            return Err(error.into());
        }
    };
    let pairs = bytes
        .chunks_exact(16)
        .zip(&slot.passes)
        .map(|(pair, &pass_id)| {
            let begin = read_u64(&pair[..8]);
            let end = read_u64(&pair[8..]);
            #[cfg(test)]
            if end < begin {
                eprintln!(
                    "reversed timestamp frame={} pass={pass_id:?} begin={begin} end={end}",
                    slot.frame_id
                );
            }
            (pass_id, begin, end)
        })
        .collect();
    drop(bytes);
    slot.readback.unmap();
    Ok(Some(pairs))
}

fn read_u64(bytes: &[u8]) -> u64 {
    u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ])
}

/// Builds a frame's pass timings from its `(pass, begin, end)` counter pairs in recording order.
fn pass_timings(pairs: &[(PassId, u64, u64)], period: f64) -> Vec<PassTiming> {
    let mut latest_end = 0_u64;
    pairs
        .iter()
        .map(|&(pass_id, begin, end)| {
            let exclusive_ns = tick_delta(begin, end).map(|_| {
                let covered_to = begin.max(latest_end);
                latest_end = latest_end.max(end);
                delta_to_ns(end.saturating_sub(covered_to), period)
            });
            PassTiming {
                pass_id,
                duration_ns: ticks_to_ns(begin, end, period),
                exclusive_ns,
            }
        })
        .collect()
}

/// None for an all-zero or reversed pair. The counter modulus is unknown, so a reversed pair is
/// rejected rather than given an invented duration.
fn tick_delta(begin: u64, end: u64) -> Option<u64> {
    if begin == 0 && end == 0 {
        return None;
    }
    end.checked_sub(begin)
}

fn ticks_to_ns(begin: u64, end: u64, period: f64) -> Option<f64> {
    tick_delta(begin, end).map(|delta| delta_to_ns(delta, period))
}

/// Precision is applied to the delta, not absolute ticks.
fn delta_to_ns(delta: u64, period: f64) -> f64 {
    let words = delta.to_le_bytes();
    let delta = f64::from(u32::from_le_bytes([words[0], words[1], words[2], words[3]]))
        + f64::from(u32::from_le_bytes([words[4], words[5], words[6], words[7]])) * 4_294_967_296.0;
    delta * period
}

#[cfg(test)]
#[path = "timing_tests.rs"]
mod tests;
