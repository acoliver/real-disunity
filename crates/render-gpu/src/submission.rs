//! Queue-wide preparation exclusion and the only command submission boundary.
//!
//! Submissions run on the authority's submission lane ([`lane`]): the recording thread pushes a
//! prepared frame's unfinished encoder and continues, and the lane finishes, submits and
//! presents it, interleaved with queue writes in push order.
mod busy;
pub mod capture;
#[cfg(any(test, feature = "test-support"))]
pub mod chronology;
mod lane;
mod lease;
mod pass;
mod staging;
use crate::PoisonedMutexGuard;
use busy::Hold;
pub use busy::{HoldKind, Holder, Refusal};
pub use lease::FrameLease;
pub use lease::FrameOwner;
pub use lease::LeaseError;
pub use pass::RecordingRenderPass;
pub use staging::StagingStatistics;
use std::cell::RefCell;
use std::hash::Hash;
use std::hash::Hasher;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

#[derive(Debug, thiserror::Error)]
pub enum PrepareError<E> {
    #[error("{0}")]
    Busy(Box<Refusal>),
    #[error("device lost: {0}")]
    DeviceLost(String),
    #[error("frame preparation failed: {0}")]
    Preparation(E),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SubmitError {
    #[error(transparent)]
    Lease(#[from] LeaseError),
    #[error(transparent)]
    Transaction(#[from] TransactionError),
    #[error("{0}")]
    Busy(Box<Refusal>),
    #[error("device lost: {0}")]
    DeviceLost(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TransactionError {
    #[error("resident encoding requires a prepared transaction")]
    Missing,
    #[error("encoder does not belong to the current transaction")]
    ForeignEncoder,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransactionStatus {
    #[default]
    Preparing,
    Submitted,
    Cancelled,
}

struct SubmissionPayload {
    commands: lane::Commands,
    leases: Vec<lease::LeaseUse>,
    transaction: u64,
    present: Option<wgpu::SurfaceTexture>,
    completion: Option<Completion>,
}

thread_local! {
    static PREPARATION: RefCell<Option<Publications>> = const { RefCell::new(None) };
}

/// Infallible CPU publications. Dropping the set discards all edits.
type PublicationList = Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>;

/// The write set of one recording frame. Only [`SubmissionAuthority`] creates one, when a frame
/// begins recording, so every set and every clone handed to a caller belongs to that frame's
/// authority and transaction.
#[derive(Clone)]
pub struct Publications {
    edits: PublicationList,
    status: Arc<Mutex<TransactionStatus>>,
    encoder: Arc<AtomicU64>,
    scope: Option<Arc<capture::WriteScope>>,
    leases: Arc<Mutex<Vec<lease::LeaseUse>>>,
    authority: SubmissionAuthority,
    /// Identifies the recording frame's staging; nonzero.
    transaction: u64,
    /// The transaction's submission once it has been pushed to the lane.
    queued: Arc<Mutex<Option<Submitted>>>,
}
impl std::fmt::Debug for Publications {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Publications")
            .field("count", &self.edits.lock().into_inner_or_poison().len())
            .finish_non_exhaustive()
    }
}
impl Publications {
    /// The nonzero serial of the transaction this publication set stages for.
    pub fn transaction_id(&self) -> u64 {
        self.transaction
    }
}

impl<E> PrepareError<E> {
    pub fn into_error(self) -> E
    where
        E: From<SubmitError>,
    {
        match self {
            Self::Busy(refusal) => SubmitError::Busy(refusal).into(),
            Self::DeviceLost(message) => SubmitError::DeviceLost(message).into(),
            Self::Preparation(error) => error,
        }
    }
}
impl Publications {
    pub fn retain_lease(
        encoder: &wgpu::CommandEncoder,
        lease: &FrameLease,
    ) -> Result<(), SubmitError> {
        let current = Self::for_encoder(encoder)?;
        current.retain(lease)
    }

    /// Keeps a resource lease alive until this transaction's GPU work has completed.
    /// Repeated retention of the same owner is idempotent.
    pub fn retain(&self, lease: &FrameLease) -> Result<(), SubmitError> {
        if self.status() != TransactionStatus::Preparing {
            return Err(TransactionError::Missing.into());
        }
        if !self
            .leases
            .lock()
            .into_inner_or_poison()
            .iter()
            .any(|usage| usage.same_owner(lease))
        {
            let usage = lease.acquire(&self.authority)?;
            self.leases.lock().into_inner_or_poison().push(usage);
        }
        Ok(())
    }
    pub fn stage(&mut self, publish: impl FnOnce() + Send + 'static) {
        if let Some(scope) = &self.scope {
            scope.reject(capture::WriteError::Unkeyed);
            return;
        }
        self.edits
            .lock()
            .into_inner_or_poison()
            .push(Box::new(publish));
    }
    /// Records a declared CPU publication or resource write in a capture segment.
    pub fn write(&self, key: capture::WriteKey) -> Result<(), capture::WriteError> {
        if let Some(scope) = &self.scope {
            if self.status() != TransactionStatus::Preparing {
                return Err(scope.reject(capture::WriteError::Closed));
            }
            scope.check(key)?;
        }
        Ok(())
    }
    pub fn stage_write(
        &mut self,
        key: capture::WriteKey,
        publish: impl FnOnce() + Send + 'static,
    ) -> Result<(), capture::WriteError> {
        self.write(key)?;
        self.edits
            .lock()
            .into_inner_or_poison()
            .push(Box::new(publish));
        Ok(())
    }
    /// The dynamically scoped write set lets encoder-only adapters stage publication. It is the
    /// recording thread's: a job system thread has no transaction, and a draw that looks for
    /// one there would lose what it stages, so the lookup panics there instead.
    ///
    /// # Panics
    ///
    /// On a shared job-system worker thread.
    pub fn current() -> Option<Self> {
        assert!(
            !worldrunner_jobs::on_worker_thread(),
            "a job system thread has no transaction; return the value to the recording thread"
        );
        PREPARATION.with(|current| current.borrow().clone())
    }
    pub fn for_encoder(encoder: &wgpu::CommandEncoder) -> Result<Self, TransactionError> {
        let current = Self::current().ok_or(TransactionError::Missing)?;
        if current.encoder.load(Ordering::Acquire) != encoder_identity(encoder) {
            return Err(TransactionError::ForeignEncoder);
        }
        Ok(current)
    }
    pub fn status(&self) -> TransactionStatus {
        *self.status.lock().into_inner_or_poison()
    }
    /// The serial of this transaction within its authority, once committed. Preparing and
    /// cancelled transactions have none. Like [`Submitted::serial`], this identifies a push
    /// to the lane, not queue completion. Each segment of an owned capture has its own serial.
    pub fn submission_serial(&self) -> Option<u64> {
        if self.status() != TransactionStatus::Submitted {
            return None;
        }
        self.queued
            .lock()
            .into_inner_or_poison()
            .as_ref()
            .map(Submitted::serial)
    }
    /// Whether the lane has handed this transaction's commands to the queue. A submitted
    /// transaction may still wait on the lane; mapping a buffer it writes before then would make
    /// the lane's submit fail, so readbacks begin their map only once this holds.
    pub fn on_queue(&self) -> bool {
        self.queued
            .lock()
            .into_inner_or_poison()
            .as_ref()
            .is_some_and(Submitted::is_submitted)
    }
    /// The authority the transaction's frame was begun from, so work that must follow the frame
    /// (a timestamp resolve, for one) can go through the same exclusion and read its serials.
    pub fn authority(&self) -> &SubmissionAuthority {
        &self.authority
    }
    /// Copies nonempty, four-byte-aligned `bytes` into reusable upload staging at a returned
    /// offset divisible by eight. The staging stays reserved until submission completes or the
    /// transaction is cancelled.
    ///
    /// # Panics
    ///
    /// After the transaction was submitted or cancelled, or when the request exceeds the device's
    /// `max_buffer_size`.
    pub fn stage_upload(&self, device: &wgpu::Device, bytes: &[u8]) -> (wgpu::Buffer, u64) {
        self.stage_upload_aligned(device, bytes, 8)
    }

    /// Stages an upload as [`Self::stage_upload`] does, with the returned offset also divisible
    /// by `alignment`, which must be a nonzero multiple of eight.
    pub fn stage_upload_aligned(
        &self,
        device: &wgpu::Device,
        bytes: &[u8],
        alignment: u64,
    ) -> (wgpu::Buffer, u64) {
        assert_eq!(
            self.status(),
            TransactionStatus::Preparing,
            "uploads are staged only while their frame records"
        );
        let authority = &self.authority.0;
        authority.staging.stage(
            device,
            &authority.census,
            self.transaction,
            bytes,
            alignment,
        )
    }
    /// Submitted capture slots may be reused only after the lease's final ticket retires.
    pub fn capture_retired(&self) -> bool {
        self.scope.as_ref().is_some_and(|scope| scope.retired())
    }
    pub fn publish(
        encoder: &wgpu::CommandEncoder,
        publish: impl FnOnce() + Send + 'static,
    ) -> Result<(), TransactionError> {
        Self::for_encoder(encoder)?.stage(publish);
        Ok(())
    }
    pub fn same_transaction(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.edits, &other.edits)
    }
    /// A live preparation or two segments of the same owned capture frame.
    pub fn same_frame(&self, other: &Self) -> bool {
        (self.same_transaction(other) && self.status() == TransactionStatus::Preparing)
            || matches!(
                (&self.scope, &other.scope),
                (Some(left), Some(right)) if left.same_capture(right)
            )
    }
}

#[derive(Debug, Default)]
struct State {
    hold: Option<Hold>,
    capture_cleanup: Option<capture::Cleanup>,
}
#[derive(Debug)]
struct Inner {
    queue: wgpu::Queue,
    /// Whether the negotiated device can execute indexed-indirect draws.
    indirect_draws: AtomicBool,
    /// Every submission and authority queue write, in push order.
    lane: lane::Lane<lane::WgpuTarget>,
    state: Mutex<State>,
    in_flight: AtomicUsize,
    lost: Arc<Mutex<Option<String>>>,
    submitted: AtomicU64,
    completed: AtomicU64,
    /// Serials whose completion callback has not finished all of its bookkeeping. A callback
    /// removes its serial last, so a serial missing here has advanced `completed`, released
    /// its `in_flight` count and dropped its leases.
    unsettled: Mutex<std::collections::BTreeSet<u64>>,
    census: crate::census::MemoryCensus,
    staging: Arc<staging::Staging>,
    transactions: AtomicU64,
}

/// Runs once the GPU has finished a submission, on whichever thread collects the completion.
pub type Completion = Box<dyn FnOnce() + Send>;

/// One pushed submission. Its serial is assigned at the push; the queue's submission index
/// exists once the lane has submitted it.
#[derive(Clone, Debug)]
pub struct Submitted {
    serial: u64,
    cell: Arc<lane::SubmittedCell<wgpu::SubmissionIndex>>,
}
impl Submitted {
    pub fn serial(&self) -> u64 {
        self.serial
    }
    /// Blocks until the lane has called `queue.submit` for this job and presented its drawable,
    /// if it carried one.
    ///
    /// # Errors
    /// `DeviceLost` when the device was lost or the lane failed before submitting it.
    pub fn index(&self) -> Result<wgpu::SubmissionIndex, SubmitError> {
        self.cell.wait().map_err(SubmitError::DeviceLost)
    }
    /// Whether the lane has submitted this job and presented its drawable (or failed it), without
    /// blocking.
    pub fn is_submitted(&self) -> bool {
        self.cell.get().is_some()
    }
}

/// Owns a queue and shares preparation and submission exclusion through clones.
#[derive(Clone, Debug)]
pub struct SubmissionAuthority(Arc<Inner>);
impl SubmissionAuthority {
    pub fn new(queue: wgpu::Queue) -> Self {
        let lost = Arc::new(Mutex::new(None));
        let staging = Arc::new(staging::Staging::default());
        let lane = lane::Lane::spawn(
            lane::WgpuTarget::new(queue.clone(), Arc::clone(&staging)),
            Arc::clone(&lost),
        );
        Self(Arc::new(Inner {
            queue,
            indirect_draws: AtomicBool::new(true),
            lane,
            state: Mutex::new(State::default()),
            in_flight: AtomicUsize::new(0),
            lost,
            submitted: AtomicU64::new(0),
            completed: AtomicU64::new(0),
            unsettled: Mutex::default(),
            census: crate::census::MemoryCensus::new(),
            staging,
            transactions: AtomicU64::new(0),
        }))
    }
    /// The resident-byte tally for resources created on this queue's device. Clones of the
    /// authority share it.
    pub fn census(&self) -> &crate::census::MemoryCensus {
        &self.0.census
    }
    /// Whether this authority's device can execute indirect draws with nonzero first instances.
    #[must_use]
    pub fn supports_indirect_draws(&self) -> bool {
        self.0.indirect_draws.load(Ordering::Relaxed)
    }

    /// Records the negotiated capabilities for this authority.
    pub fn set_indirect_draw_support(&self, flags: wgpu::DownlevelFlags, features: wgpu::Features) {
        let supported = flags.contains(wgpu::DownlevelFlags::INDIRECT_EXECUTION)
            && features.contains(wgpu::Features::INDIRECT_FIRST_INSTANCE);
        self.0.indirect_draws.store(supported, Ordering::Relaxed);
    }
    /// Counters of the reusable upload staging behind [`Publications::stage_upload`].
    pub fn upload_staging(&self) -> StagingStatistics {
        self.0.staging.statistics()
    }
    pub fn same_authority(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    /// Nanoseconds per timestamp tick on this queue.
    pub fn timestamp_period(&self) -> f32 {
        self.0.queue.get_timestamp_period()
    }
    /// Writes `bytes` into `buffer` on the submission lane, after every submission pushed
    /// before this call and before every one pushed after it.
    pub fn write_buffer(&self, buffer: &wgpu::Buffer, offset: u64, bytes: &[u8]) {
        self.0.lane.push(lane::Job::Write(lane::WriteJob::Buffer {
            buffer: buffer.clone(),
            offset,
            bytes: bytes.to_vec(),
        }));
    }
    /// Writes texels on the submission lane, ordered like [`Self::write_buffer`].
    pub fn write_texture(
        &self,
        texture: wgpu::TexelCopyTextureInfo<'_>,
        bytes: &[u8],
        layout: wgpu::TexelCopyBufferLayout,
        size: wgpu::Extent3d,
    ) {
        self.0.lane.push(lane::Job::Write(lane::WriteJob::Texture {
            texture: wgpu::TexelCopyTextureInfoBase {
                texture: texture.texture.clone(),
                mip_level: texture.mip_level,
                origin: texture.origin,
                aspect: texture.aspect,
            },
            bytes: bytes.to_vec(),
            layout,
            size,
        }));
    }
    /// Blocks until the lane has run every job pushed before this call.
    ///
    /// # Errors
    /// `DeviceLost` when the device was lost or the lane failed.
    pub fn wait_submitted(&self) -> Result<(), SubmitError> {
        let flushed = Arc::<lane::SubmittedCell<()>>::default();
        self.0.lane.push(lane::Job::Flush(Arc::clone(&flushed)));
        flushed.wait().map_err(SubmitError::DeviceLost)
    }
    /// Holds the lane until the returned sender sends or is dropped; jobs pushed meanwhile
    /// queue behind the hold.
    #[cfg(test)]
    pub(crate) fn hold_lane(&self) -> std::sync::mpsc::Sender<()> {
        let (release, held) = std::sync::mpsc::channel();
        self.0.lane.push(lane::Job::Hold(held));
        release
    }
    pub fn report_device_loss(&self, message: String) {
        *self.0.lost.lock().into_inner_or_poison() = Some(message);
    }
    /// Reports loss without retaining the queue, which itself retains the device.
    pub fn device_loss_reporter(&self) -> impl Fn(String) + Send + 'static {
        let lost = Arc::clone(&self.0.lost);
        move |message| *lost.lock().into_inner_or_poison() = Some(message)
    }
    pub fn check_device(&self) -> Result<(), SubmitError> {
        if let Some(lost) = &*self.0.lost.lock().into_inner_or_poison() {
            return Err(SubmitError::DeviceLost(lost.clone()));
        }
        Ok(())
    }
    pub fn is_idle(&self) -> bool {
        self.retire_capture();
        let state = self.0.state.lock().unwrap();
        state.hold.is_none() && self.0.in_flight.load(Ordering::Acquire) == 0
    }
    /// Reserves queue-wide idle exclusion until the guard is dropped.
    #[track_caller]
    pub fn try_configuration(&self) -> Result<ConfigurationGuard, SubmitError> {
        let at = std::panic::Location::caller();
        self.retire_capture();
        self.check_device()?;
        let mut state = self.0.state.lock().unwrap();
        let in_flight = self.0.in_flight.load(Ordering::Acquire);
        busy::admit(state.hold.as_ref(), in_flight, "try_configuration", at)?;
        state.hold = Some(Hold::new(HoldKind::Configuration, at));
        Ok(ConfigurationGuard(self.clone()))
    }
    /// Replacements exclude unsubmitted work but permit older generations in flight.
    #[track_caller]
    pub fn try_replacement(&self) -> Result<ConfigurationGuard, SubmitError> {
        let at = std::panic::Location::caller();
        self.retire_capture();
        let mut state = self.0.state.lock().unwrap();
        if let Some(lost) = &*self.0.lost.lock().into_inner_or_poison() {
            return Err(SubmitError::DeviceLost(lost.clone()));
        }
        busy::admit(state.hold.as_ref(), 0, "try_replacement", at)?;
        state.hold = Some(Hold::new(HoldKind::Replacement, at));
        Ok(ConfigurationGuard(self.clone()))
    }
    /// Removes a resource without reserving configuration exclusion. Admission waits for this
    /// short operation on the state mutex instead of observing a temporary configuring state.
    #[track_caller]
    pub fn with_release<T>(&self, release: impl FnOnce(u64) -> T) -> Result<T, SubmitError> {
        let at = std::panic::Location::caller();
        self.retire_capture();
        let state = self.0.state.lock().unwrap();
        if let Some(lost) = &*self.0.lost.lock().into_inner_or_poison() {
            return Err(SubmitError::DeviceLost(lost.clone()));
        }
        busy::admit(state.hold.as_ref(), 0, "with_release", at)?;
        Ok(release(self.submitted_serial()))
    }
    pub fn submitted_serial(&self) -> u64 {
        self.0.submitted.load(Ordering::Acquire)
    }
    pub fn completed_serial(&self) -> u64 {
        self.0.completed.load(Ordering::Acquire)
    }
    /// Whether every submission up to `serial` has finished its completion bookkeeping. The
    /// callback that does it runs on whichever thread's poll collected it, which can be after
    /// another thread's wait for the same submission has returned.
    pub fn settled_through(&self, serial: u64) -> bool {
        self.0
            .unsettled
            .lock()
            .into_inner_or_poison()
            .first()
            .is_none_or(|&first| first > serial)
    }
    #[track_caller]
    pub fn begin(&self, device: &wgpu::Device) -> Result<RecordingFrame, SubmitError> {
        let at = std::panic::Location::caller();
        self.retire_capture();
        {
            let mut state = self.0.state.lock().unwrap();
            if let Some(lost) = &*self.0.lost.lock().into_inner_or_poison() {
                return Err(SubmitError::DeviceLost(lost.clone()));
            }
            busy::admit(state.hold.as_ref(), 0, "begin", at)?;
            state.hold = Some(Hold::new(HoldKind::Frame, at));
        }
        Ok(self.record(device, None, true))
    }
    /// Begins recording a frame with a new transaction's write set, the only place one is made.
    fn record(
        &self,
        device: &wgpu::Device,
        scope: Option<Arc<capture::WriteScope>>,
        reserved: bool,
    ) -> RecordingFrame {
        let publications = Publications {
            edits: PublicationList::default(),
            status: Arc::default(),
            encoder: Arc::default(),
            scope,
            leases: Arc::default(),
            authority: self.clone(),
            transaction: self.0.transactions.fetch_add(1, Ordering::AcqRel) + 1,
            queued: Arc::default(),
        };
        let frame = PreparedFrame {
            authority: self.clone(),
            commands: None,
            publications,
            reserved,
            valid_encoder: true,
        };
        let encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("prepared frame"),
        });
        frame
            .publications
            .encoder
            .store(encoder_identity(&encoder), Ordering::Release);
        let previous =
            PREPARATION.with(|current| current.replace(Some(frame.publications.clone())));
        RecordingFrame {
            frame,
            encoder,
            _restore: PreparationRestore { previous },
        }
    }
    #[track_caller]
    pub fn prepare<E>(
        &self,
        device: &wgpu::Device,
        prepare: impl FnOnce(&mut wgpu::CommandEncoder, &mut Publications) -> Result<(), E>,
    ) -> Result<PreparedFrame, PrepareError<E>> {
        let mut recording = self.begin(device).map_err(|error| match error {
            SubmitError::Busy(refusal) => PrepareError::Busy(refusal),
            SubmitError::DeviceLost(message) => PrepareError::DeviceLost(message),
            SubmitError::Transaction(_) | SubmitError::Lease(_) => {
                unreachable!("begin does not accept an encoder or lease")
            }
        })?;
        let mut publications = recording.publications();
        prepare(&mut recording, &mut publications).map_err(PrepareError::Preparation)?;
        Ok(recording.finish())
    }
    /// Convenience work shares exclusion with prepared frames, including load and capture work.
    /// Pushes finished command buffers to the lane without waiting for their submission.
    #[track_caller]
    pub fn submit_commands(
        &self,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
    ) -> Result<Submitted, SubmitError> {
        self.push_commands(commands, None, None)
    }
    /// [`Self::submit_commands`] with a drawable the lane presents right after the submit and a
    /// completion that runs after the authority's own completion bookkeeping.
    #[track_caller]
    pub(crate) fn push_commands(
        &self,
        commands: impl IntoIterator<Item = wgpu::CommandBuffer>,
        present: Option<wgpu::SurfaceTexture>,
        completion: Option<Completion>,
    ) -> Result<Submitted, SubmitError> {
        let at = std::panic::Location::caller();
        self.retire_capture();
        let mut state = self.0.state.lock().unwrap();
        busy::admit(state.hold.as_ref(), 0, "submit_commands", at)?;
        let commands = lane::Commands {
            encoder: None,
            buffers: commands.into_iter().collect(),
        };
        self.enqueue(
            &mut state,
            SubmissionPayload {
                commands,
                leases: Vec::new(),
                transaction: 0,
                present,
                completion,
            },
        )
    }
    /// The recording-thread half of a submission: checks, serial, in-flight count, leases and
    /// completion bookkeeping, then the push. The lane does the rest in push order.
    fn enqueue(
        &self,
        _state: &mut State,
        payload: SubmissionPayload,
    ) -> Result<Submitted, SubmitError> {
        let SubmissionPayload {
            commands,
            leases,
            transaction,
            present,
            completion,
        } = payload;
        for usage in &leases {
            usage.check()?;
        }
        self.check_device()?;
        self.0.in_flight.fetch_add(1, Ordering::Release);
        let serial = self.0.submitted.fetch_add(1, Ordering::AcqRel) + 1;
        for usage in &leases {
            usage.submitted(serial);
        }
        self.0
            .unsettled
            .lock()
            .into_inner_or_poison()
            .insert(serial);
        // The lane's submit may dispatch earlier callbacks synchronously. They take no
        // submission lock, and the lane holds none across the registration.
        let inner = Arc::downgrade(&self.0);
        let cell = Arc::<lane::SubmittedCell<wgpu::SubmissionIndex>>::default();
        self.0.lane.push(lane::Job::Submit(lane::SubmitJob {
            commands,
            transaction,
            present,
            completion: Box::new(move || {
                let retained = leases;
                if let Some(inner) = inner.upgrade() {
                    inner.completed.fetch_max(serial, Ordering::AcqRel);
                    inner.in_flight.fetch_sub(1, Ordering::AcqRel);
                    drop(retained);
                    inner
                        .unsettled
                        .lock()
                        .into_inner_or_poison()
                        .remove(&serial);
                }
                if let Some(completion) = completion {
                    completion();
                }
            }),
            submitted: Arc::clone(&cell),
        }));
        Ok(Submitted { serial, cell })
    }
}

/// Owns exactly one unsubmitted encoder and its resident write set.
/// Submission and cancellation consume the handle. Drop never submits work.
#[must_use = "submit or cancel the prepared frame"]
pub struct PreparedFrame {
    authority: SubmissionAuthority,
    /// The unfinished encoder; the lane finishes it.
    commands: Option<wgpu::CommandEncoder>,
    publications: Publications,
    reserved: bool,
    valid_encoder: bool,
}
impl std::fmt::Debug for PreparedFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedFrame").finish_non_exhaustive()
    }
}
impl PreparedFrame {
    /// Submission serials are local to one authority, even for a shared queue.
    pub fn belongs_to(&self, authority: &SubmissionAuthority) -> bool {
        self.authority.same_authority(authority)
    }

    pub fn cancel(self) {}

    /// Records `commands` after everything the frame already recorded, into the same unfinished
    /// encoder, so they reach the queue in the frame's own submission. A presenting frame copies
    /// its output into the drawable this way once the drawable is acquired at submit.
    pub fn record_after(&mut self, commands: impl FnOnce(&mut wgpu::CommandEncoder)) {
        if let Some(encoder) = self.commands.as_mut() {
            commands(encoder);
        }
    }
    /// Pushes the frame to the lane and returns at once: its publications are committed and the
    /// next frame may begin while the lane finishes and submits this one. Callers that need the
    /// GPU to have the work wait on [`Submitted::index`].
    pub fn submit(self) -> Result<Submitted, SubmitError> {
        self.enqueue(None, None)
    }
    /// [`Self::submit`] with a drawable the lane presents right after the frame's submit and a
    /// completion that runs after the authority's own completion bookkeeping.
    pub(crate) fn enqueue(
        mut self,
        present: Option<wgpu::SurfaceTexture>,
        completion: Option<Completion>,
    ) -> Result<Submitted, SubmitError> {
        let submitted = self.push(present, completion)?;
        self.commit();
        self.authority.0.state.lock().unwrap().hold = None;
        self.reserved = false;
        Ok(submitted)
    }
    fn push(
        &mut self,
        present: Option<wgpu::SurfaceTexture>,
        completion: Option<Completion>,
    ) -> Result<Submitted, SubmitError> {
        if !self.valid_encoder {
            return Err(TransactionError::ForeignEncoder.into());
        }
        let mut state = self.authority.0.state.lock().unwrap();
        let commands = lane::Commands {
            encoder: self.commands.take(),
            buffers: Vec::new(),
        };
        let submitted = self.authority.enqueue(
            &mut state,
            SubmissionPayload {
                commands,
                leases: std::mem::take(
                    &mut *self.publications.leases.lock().into_inner_or_poison(),
                ),
                transaction: self.publications.transaction,
                present,
                completion,
            },
        )?;
        drop(state);
        *self.publications.queued.lock().into_inner_or_poison() = Some(submitted.clone());
        Ok(submitted)
    }
    fn commit(&mut self) {
        *self.publications.status.lock().into_inner_or_poison() = TransactionStatus::Submitted;
        let edits = std::mem::take(&mut *self.publications.edits.lock().into_inner_or_poison());
        for publish in edits {
            publish();
        }
    }
}
impl Drop for PreparedFrame {
    fn drop(&mut self) {
        if self.publications.status() == TransactionStatus::Preparing {
            *self.publications.status.lock().into_inner_or_poison() = TransactionStatus::Cancelled;
        }
        self.publications
            .edits
            .lock()
            .into_inner_or_poison()
            .clear();
        self.publications
            .leases
            .lock()
            .into_inner_or_poison()
            .clear();
        // Only a frame that never reached the queue still holds mapped, recording staging.
        if self.publications.status() == TransactionStatus::Cancelled {
            self.authority
                .0
                .staging
                .cancel(self.publications.transaction);
        }
        if self.reserved {
            self.authority.0.state.lock().into_inner_or_poison().hold = None;
        }
    }
}

fn encoder_identity(encoder: &wgpu::CommandEncoder) -> u64 {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    encoder.hash(&mut hash);
    hash.finish()
}

/// Holds submission exclusion across native surface configuration.
pub struct ConfigurationGuard(SubmissionAuthority);
impl ConfigurationGuard {
    pub fn belongs_to(&self, authority: &SubmissionAuthority) -> bool {
        self.0.same_authority(authority)
    }
}
impl Drop for ConfigurationGuard {
    fn drop(&mut self) {
        self.0.0.state.lock().into_inner_or_poison().hold = None;
    }
}

/// Restores the previous dynamically scoped frame when recording ends or unwinds.
struct PreparationRestore {
    previous: Option<Publications>,
}
impl Drop for PreparationRestore {
    fn drop(&mut self) {
        PREPARATION.with(|current| *current.borrow_mut() = self.previous.take());
    }
}

/// Owns the encoder and its bound publication scope while recording.
/// Finish returns a consuming frame; dropping either handle cancels publication.
pub struct RecordingFrame {
    // Fields drop in this order: the outer scope is back before the frame discards its edits.
    _restore: PreparationRestore,
    frame: PreparedFrame,
    encoder: wgpu::CommandEncoder,
}
impl RecordingFrame {
    /// The frame's write set, for the callback that records it.
    fn publications(&self) -> Publications {
        self.frame.publications.clone()
    }
    pub fn finish(self) -> PreparedFrame {
        let Self {
            mut frame,
            encoder,
            _restore,
        } = self;
        frame.valid_encoder =
            frame.publications.encoder.load(Ordering::Acquire) == encoder_identity(&encoder);
        frame.commands = Some(encoder);
        frame
    }
}
impl std::ops::Deref for RecordingFrame {
    type Target = wgpu::CommandEncoder;
    fn deref(&self) -> &Self::Target {
        &self.encoder
    }
}
impl std::ops::DerefMut for RecordingFrame {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.encoder
    }
}
