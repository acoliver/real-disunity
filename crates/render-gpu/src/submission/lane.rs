//! The submission lane: one thread per [`super::SubmissionAuthority`] that finishes, submits and
//! presents prepared frames and performs queue writes, strictly in the order they were pushed.
//!
//! The recording thread hands over an unfinished command encoder, so `CommandEncoder::finish`
//! (where wgpu replays recorded passes into the backend), the submission itself and the present
//! leave it, and the next frame can record while this one finishes. Queue writes travel the same
//! lane, so every write reaches the queue between the same two submissions as when the recording
//! thread submitted directly.
//!
//! A job that panics, or any job once device loss has been reported, records the loss in the
//! authority's shared slot; every later job fails with that message instead of running.
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, mpsc};
use std::thread::ThreadId;

pub(super) use super::Completion;

/// What the lane drives: wgpu in production, a recorder in device-free tests (the same seam as
/// staging's buffer-independent `Pool`). The lane calls, for each submission and in this order,
/// [`Self::finish`], [`Self::unmap`], [`Self::submit`], [`Self::remap`], then [`Self::present`].
pub(super) trait LaneTarget: Send + 'static {
    type Write: Send;
    type Commands: Send;
    type Finished;
    type Staged;
    type Present: Send;
    type Index: Clone + Send;
    fn write(&mut self, write: Self::Write);
    fn finish(&mut self, commands: Self::Commands) -> Self::Finished;
    /// Unmaps the staging `transaction` filled; 0 owns none.
    fn unmap(&mut self, transaction: u64) -> Self::Staged;
    /// Submits and registers `completion` for exactly this submission.
    fn submit(&mut self, finished: Self::Finished, completion: Completion) -> Self::Index;
    /// Asks for the staging to be mapped again once the GPU is done with it.
    fn remap(&mut self, staged: Self::Staged);
    fn present(&mut self, present: Self::Present);
}

pub(super) enum Job<T: LaneTarget> {
    Write(T::Write),
    Submit(SubmitJob<T>),
    /// Completes once every job pushed before it has run.
    Flush(Arc<SubmittedCell<()>>),
    /// Holds the lane until its sender sends or is dropped, so a test can queue work behind it.
    #[cfg(test)]
    Hold(mpsc::Receiver<()>),
}

pub(super) struct SubmitJob<T: LaneTarget> {
    pub(super) commands: T::Commands,
    /// The staging owner, 0 when the commands staged nothing.
    pub(super) transaction: u64,
    /// Presented right after this submission.
    pub(super) present: Option<T::Present>,
    pub(super) completion: Completion,
    pub(super) submitted: Arc<SubmittedCell<T::Index>>,
}

/// One job's outcome: the submission index once the lane has submitted the job and presented its
/// drawable, or the loss message.
pub(crate) struct SubmittedCell<I> {
    state: Mutex<Option<Result<I, String>>>,
    ready: Condvar,
}
impl<I> Default for SubmittedCell<I> {
    fn default() -> Self {
        Self {
            state: Mutex::new(None),
            ready: Condvar::new(),
        }
    }
}
impl<I> std::fmt::Debug for SubmittedCell<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("SubmittedCell")
            .field(
                "state",
                &match &*state {
                    None => "queued",
                    Some(Ok(_)) => "submitted",
                    Some(Err(_)) => "failed",
                },
            )
            .finish_non_exhaustive()
    }
}
impl<I: Clone> SubmittedCell<I> {
    /// The first outcome wins; a panic after the submission leaves it submitted.
    pub(super) fn complete(&self, outcome: Result<I, String>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.is_none() {
            *state = Some(outcome);
            self.ready.notify_all();
        }
    }
    /// Blocks until the lane has run the job or failed it.
    pub(crate) fn wait(&self) -> Result<I, String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(outcome) = &*state {
                return outcome.clone();
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
    pub(crate) fn get(&self) -> Option<Result<I, String>> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The lane thread and the sending end of its job queue. Dropping it lets the thread run every
/// job already pushed, then waits for the thread to finish.
pub(super) struct Lane<T: LaneTarget> {
    sender: Option<mpsc::Sender<Job<T>>>,
    /// Disconnects once the lane loop has returned (or unwound). In a mutex only so the lane is
    /// `Sync`; nothing else receives on it.
    finished: Mutex<mpsc::Receiver<()>>,
    /// The lane loop's thread, set when the loop starts.
    thread: Arc<OnceLock<ThreadId>>,
}
impl<T: LaneTarget> std::fmt::Debug for Lane<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lane").finish_non_exhaustive()
    }
}
impl<T: LaneTarget> Lane<T> {
    /// `lost` is the authority's device-loss slot: the lane fails every job once it is set and
    /// sets it itself when a job panics.
    pub(super) fn spawn(target: T, lost: Arc<Mutex<Option<String>>>) -> Self {
        let (sender, jobs) = mpsc::channel();
        let (running, finished) = mpsc::channel::<()>();
        let thread = Arc::new(OnceLock::new());
        let lane_thread = Arc::clone(&thread);
        start(move || {
            let _running = running;
            lane_thread.get_or_init(|| std::thread::current().id());
            run(target, &jobs, &lost);
        });
        Self {
            sender: Some(sender),
            finished: Mutex::new(finished),
            thread,
        }
    }
    pub(super) fn push(&self, job: Job<T>) {
        let sender = self.sender.as_ref().expect("a live lane has a sender");
        if let Err(mpsc::SendError(job)) = sender.send(job) {
            fail(job, "the render submission lane has stopped");
        }
    }
}
impl<T: LaneTarget> Drop for Lane<T> {
    fn drop(&mut self) {
        drop(self.sender.take());
        // The last authority can drop inside a completion callback that the lane's own submit
        // dispatched; the thread then ends by itself once the queue is drained.
        if self.thread.get() != Some(&std::thread::current().id()) {
            // Job panics are caught and recorded as device loss inside the thread, so the loop
            // returns; the only message is the disconnect.
            let finished = self
                .finished
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner);
            let _ = finished.recv();
        }
    }
}

const LANE_NAME: &str = "render submission lane";

/// Starts the lane loop in the user-interactive quality-of-service class. A `std::thread` starts
/// in the default class while the application's main thread is user-interactive, so under CPU
/// contention the scheduler can run other processes ahead of the lane the main thread waits on.
/// `pthread_set_qos_class_self_np` is unsafe, which this crate forbids; a serial dispatch queue
/// with a user-interactive attribute runs the loop on a thread of that class through a safe API.
#[cfg(target_vendor = "apple")]
fn start(lane: impl FnOnce() + Send + 'static) {
    use dispatch2::{DispatchQoS, DispatchQueue, DispatchQueueAttr};
    use objc2_foundation::{NSString, NSThread};
    let attribute = DispatchQueueAttr::with_qos_class(None, DispatchQoS::UserInteractive, 0);
    DispatchQueue::new(LANE_NAME, Some(&attribute)).exec_async(move || {
        let thread = NSThread::currentThread();
        thread.setName(Some(&NSString::from_str(LANE_NAME)));
        lane();
        // The worker returns to libdispatch's pool.
        thread.setName(None);
    });
}

#[cfg(not(target_vendor = "apple"))]
fn start(lane: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(LANE_NAME.into())
        .spawn(lane)
        .expect("spawn the render submission lane");
}

fn run<T: LaneTarget>(mut target: T, jobs: &mpsc::Receiver<Job<T>>, lost: &Mutex<Option<String>>) {
    for job in jobs {
        let reported = lost.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some(message) = reported {
            fail(job, &message);
            continue;
        }
        let submitted = match &job {
            Job::Submit(submit) => Some(Arc::clone(&submit.submitted)),
            _ => None,
        };
        let flushed = match &job {
            Job::Flush(cell) => Some(Arc::clone(cell)),
            _ => None,
        };
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| execute(&mut target, job))) {
            let message = format!(
                "the render submission lane panicked: {}",
                panic_message(&*payload)
            );
            let mut slot = lost.lock().unwrap_or_else(PoisonError::into_inner);
            let message = slot.get_or_insert(message).clone();
            drop(slot);
            if let Some(cell) = submitted {
                cell.complete(Err(message.clone()));
            }
            if let Some(cell) = flushed {
                cell.complete(Err(message));
            }
        }
    }
}

fn execute<T: LaneTarget>(target: &mut T, job: Job<T>) {
    match job {
        Job::Write(write) => target.write(write),
        Job::Submit(job) => {
            let finished = target.finish(job.commands);
            let staged = target.unmap(job.transaction);
            let index = target.submit(finished, job.completion);
            target.remap(staged);
            // Completed only after the present: the surface allows one acquired drawable, so the
            // recording thread acquires the next one once this job's outcome is known.
            if let Some(present) = job.present {
                target.present(present);
            }
            job.submitted.complete(Ok(index));
        }
        Job::Flush(cell) => cell.complete(Ok(())),
        #[cfg(test)]
        Job::Hold(release) => {
            let _ = release.recv();
        }
    }
}

/// Drops a job that will never run. Its completion never runs either: the device is lost.
fn fail<T: LaneTarget>(job: Job<T>, message: &str) {
    match job {
        Job::Write(_) => {}
        Job::Submit(job) => job.submitted.complete(Err(message.to_owned())),
        Job::Flush(cell) => cell.complete(Err(message.to_owned())),
        #[cfg(test)]
        Job::Hold(_) => {}
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload")
}

/// A queue write, run on the lane between the submissions it was pushed between.
pub(super) enum WriteJob {
    Buffer {
        buffer: wgpu::Buffer,
        offset: u64,
        bytes: Vec<u8>,
    },
    Texture {
        texture: wgpu::TexelCopyTextureInfoBase<wgpu::Texture>,
        bytes: Vec<u8>,
        layout: wgpu::TexelCopyBufferLayout,
        size: wgpu::Extent3d,
    },
}

/// A submission's commands: the frame's unfinished encoder, finished on the lane, followed by
/// command buffers the caller finished itself.
pub(super) struct Commands {
    pub(super) encoder: Option<wgpu::CommandEncoder>,
    pub(super) buffers: Vec<wgpu::CommandBuffer>,
}

/// The production target: the authority's queue and upload staging.
pub(super) struct WgpuTarget {
    queue: wgpu::Queue,
    staging: Arc<super::staging::Staging>,
}
impl WgpuTarget {
    pub(super) fn new(queue: wgpu::Queue, staging: Arc<super::staging::Staging>) -> Self {
        Self { queue, staging }
    }
}
impl LaneTarget for WgpuTarget {
    type Write = WriteJob;
    type Commands = Commands;
    type Finished = Vec<wgpu::CommandBuffer>;
    type Staged = Vec<super::staging::Submitted>;
    type Present = wgpu::SurfaceTexture;
    type Index = wgpu::SubmissionIndex;
    fn write(&mut self, write: WriteJob) {
        match write {
            WriteJob::Buffer {
                buffer,
                offset,
                bytes,
            } => self.queue.write_buffer(&buffer, offset, &bytes),
            WriteJob::Texture {
                texture,
                bytes,
                layout,
                size,
            } => self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture.texture,
                    mip_level: texture.mip_level,
                    origin: texture.origin,
                    aspect: texture.aspect,
                },
                &bytes,
                layout,
                size,
            ),
        }
    }
    fn finish(&mut self, commands: Commands) -> Vec<wgpu::CommandBuffer> {
        commands
            .encoder
            .map(wgpu::CommandEncoder::finish)
            .into_iter()
            .chain(commands.buffers)
            .collect()
    }
    fn unmap(&mut self, transaction: u64) -> Self::Staged {
        self.staging.unmap(transaction)
    }
    fn submit(
        &mut self,
        finished: Vec<wgpu::CommandBuffer>,
        completion: Completion,
    ) -> wgpu::SubmissionIndex {
        let index = self.queue.submit(finished);
        // Registered before any later submission, so it follows exactly this one.
        self.queue.on_submitted_work_done(completion);
        index
    }
    fn remap(&mut self, staged: Self::Staged) {
        super::staging::Staging::remap(staged);
    }
    fn present(&mut self, present: wgpu::SurfaceTexture) {
        self.queue.present(present);
    }
}

#[cfg(test)]
#[path = "lane_tests.rs"]
mod tests;
