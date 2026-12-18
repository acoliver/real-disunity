//! The thread that builds the player's offscreen frames.
//!
//! Adapting a frame reads the world's snapshot, so it stays on the caller's thread. What it leaves
//! pending, making room and building the frame's operations, runs here and only here: every frame
//! the player builds, ordinary, terminal or flushed, goes through this thread, and a caller that
//! needs the result waits for it. The thread locks the host only while it builds.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use worldrunner_render_program::unity::offscreen::{OffscreenError, Refusal};

use super::flush::PendingBuild;
use super::{FrameBuild, OffscreenHost};

/// Work for the build thread.
pub(crate) enum BuildJob {
    /// The build half of a frame the caller adapted.
    Pending(Box<PendingBuild>),
}

/// The build thread, and the channels to it.
pub(crate) struct BuildWorker {
    jobs: Option<SyncSender<BuildJob>>,
    done: Receiver<Result<FrameBuild, Refusal>>,
    thread: Option<JoinHandle<()>>,
}

impl BuildWorker {
    /// Starts the thread that builds the frames of `host`.
    ///
    /// # Errors
    /// Fails when the thread cannot be started.
    pub(crate) fn spawn(host: Arc<Mutex<OffscreenHost>>) -> std::io::Result<Self> {
        let (jobs, inbox) = sync_channel(1);
        let (outbox, done) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("offscreen-build".to_owned())
            .spawn(move || serve(&host, &inbox, &outbox))?;
        Ok(Self {
            jobs: Some(jobs),
            done,
            thread: Some(thread),
        })
    }

    /// Runs `job` on the build thread and waits for its frame. The caller must not hold the host's
    /// lock, which the thread takes to build.
    ///
    /// # Errors
    /// Fails with the build's refusal, or with a frame-wide refusal when the thread has stopped.
    pub(crate) fn run(&self, job: BuildJob) -> Result<FrameBuild, Refusal> {
        let sent = self
            .jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send(job).is_ok());
        if !sent {
            return Err(stopped());
        }
        self.done.recv().unwrap_or_else(|_| Err(stopped()))
    }
}

impl Drop for BuildWorker {
    fn drop(&mut self) {
        // Closing the job channel ends the thread's loop.
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            // A thread that panicked has already reported it; there is nothing left to stop.
            let _ = thread.join();
        }
    }
}

fn serve(
    host: &Mutex<OffscreenHost>,
    inbox: &Receiver<BuildJob>,
    outbox: &SyncSender<Result<FrameBuild, Refusal>>,
) {
    for job in inbox {
        let built = match job {
            BuildJob::Pending(pending) => host
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .build_pending(pending),
        };
        if outbox.send(built).is_err() {
            break;
        }
    }
}

fn stopped() -> Refusal {
    Refusal::from(OffscreenError::Refused(
        "the offscreen build thread has stopped".to_owned(),
    ))
}
