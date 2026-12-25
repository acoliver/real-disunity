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
use worldrunner_scene_viewer::cpu_profile::{CpuProfile, SpanBatch, WorkerSpans};
#[cfg(any(test, feature = "test-support"))]
use worldrunner_scene_viewer::entry_observation::{self, Observation};

use super::flush::{PendingBuild, PendingFlush};
use super::{FlushError, FlushOutcome, FrameBuild, OffscreenHost};

/// Work for the build thread.
pub(crate) enum BuildJob {
    /// The build half of a frame the caller adapted.
    Pending(Box<PendingBuild>),
    /// The build, submission and read back of a GPU flush the caller adapted.
    Flush(Box<PendingFlush>),
}

/// What the build thread gives back for a job.
enum Built {
    Frame(Box<Result<FrameBuild, Refusal>>),
    Flush(Box<Result<FlushOutcome, FlushError>>),
}

/// What the caller is recording of its own thread's work. The build thread records the same of a
/// job the caller waits for, and the caller adds it to its own.
#[derive(Clone, Copy)]
struct Watch {
    /// The update the caller records its spans for, when it is profiling.
    profile: Option<u64>,
    #[cfg(any(test, feature = "test-support"))]
    observe: bool,
}

/// What the build thread recorded of one job.
struct Evidence {
    spans: Option<SpanBatch>,
    #[cfg(any(test, feature = "test-support"))]
    observation: Option<Observation>,
}

impl Watch {
    fn current() -> Self {
        Self {
            profile: CpuProfile::current_frame(),
            #[cfg(any(test, feature = "test-support"))]
            observe: entry_observation::observing(),
        }
    }

    /// Runs `job` on this thread and records what the caller is recording.
    fn record(self, job: impl FnOnce() -> Built) -> (Built, Evidence) {
        let spans = self.profile.map(|_| CpuProfile::worker());
        let recorder = spans.as_ref().and_then(WorkerSpans::install);
        if let Some(frame) = self.profile {
            CpuProfile::frame(frame);
        }
        #[cfg(any(test, feature = "test-support"))]
        let (built, observation) = self.observed(job);
        #[cfg(not(any(test, feature = "test-support")))]
        let built = job();
        if self.profile.is_some() {
            CpuProfile::encode_counters();
        } else {
            worldrunner_render_post::contracts::take_encode_stats();
        }
        drop(recorder);
        let evidence = Evidence {
            spans: spans.map(|spans| spans.take()),
            #[cfg(any(test, feature = "test-support"))]
            observation,
        };
        (built, evidence)
    }

    #[cfg(any(test, feature = "test-support"))]
    fn observed(self, job: impl FnOnce() -> Built) -> (Built, Option<Observation>) {
        if !self.observe {
            return (job(), None);
        }
        let mut built = None;
        let observation = entry_observation::observe(|| built = Some(job()));
        (built.expect("the observed job ran"), Some(observation))
    }
}

impl Evidence {
    /// Adds what the build thread recorded to the calling thread's records.
    fn absorb(self) {
        if let Some(spans) = self.spans {
            CpuProfile::merge_waited(spans);
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(observation) = self.observation {
            entry_observation::absorb(observation);
        }
    }
}

/// The build thread, and the channels to it.
pub(crate) struct BuildWorker {
    jobs: Option<SyncSender<(BuildJob, Watch)>>,
    done: Receiver<(Built, Evidence)>,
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
    pub(crate) fn run(&self, pending: Box<PendingBuild>) -> Result<FrameBuild, Refusal> {
        match self.exchange(BuildJob::Pending(pending)) {
            Some(Built::Frame(built)) => *built,
            _ => Err(stopped()),
        }
    }

    /// Runs a flush on the build thread and waits for its outcome. The caller must not hold the
    /// host's lock.
    ///
    /// # Errors
    /// Fails as the flush does, or with a refusal when the thread has stopped.
    pub(crate) fn run_flush(&self, pending: Box<PendingFlush>) -> Result<FlushOutcome, FlushError> {
        match self.exchange(BuildJob::Flush(pending)) {
            Some(Built::Flush(outcome)) => *outcome,
            _ => Err(FlushError::Offscreen(stopped().error)),
        }
    }

    /// Sends `job` and waits for what the thread gives back, or `None` when it has stopped. What
    /// the thread recorded of the job joins this thread's records.
    fn exchange(&self, job: BuildJob) -> Option<Built> {
        let watch = Watch::current();
        let sent = self
            .jobs
            .as_ref()
            .is_some_and(|jobs| jobs.send((job, watch)).is_ok());
        let (built, evidence) = sent.then(|| self.done.recv().ok()).flatten()?;
        evidence.absorb();
        Some(built)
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
    inbox: &Receiver<(BuildJob, Watch)>,
    outbox: &SyncSender<(Built, Evidence)>,
) {
    for (job, watch) in inbox {
        let mut host = host.lock().unwrap_or_else(PoisonError::into_inner);
        let done = watch.record(|| match job {
            BuildJob::Pending(pending) => Built::Frame(Box::new(host.build_pending(pending))),
            BuildJob::Flush(pending) => Built::Flush(Box::new(host.run_flush(pending))),
        });
        drop(host);
        if outbox.send(done).is_err() {
            break;
        }
    }
}

fn stopped() -> Refusal {
    Refusal::from(OffscreenError::Refused(
        "the offscreen build thread has stopped".to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldrunner_render_post::contracts::encode_stats::{self, EncodeStats};

    fn job(seed: usize) -> impl FnOnce() -> Built {
        move || {
            encode_stats::seed(EncodeStats {
                operations_validated: seed,
                ..EncodeStats::default()
            });
            Built::Frame(Box::new(Err(Refusal::from(OffscreenError::Refused(
                "test".to_owned(),
            )))))
        }
    }

    fn record(profile: Option<u64>, seed: usize) -> Evidence {
        let watch = Watch {
            profile,
            #[cfg(any(test, feature = "test-support"))]
            observe: false,
        };
        watch.record(job(seed)).1
    }

    #[test]
    fn profiled_jobs_report_encode_counts_once_and_unprofiled_jobs_clear_them() {
        let evidence = std::thread::spawn(|| {
            [
                record(Some(5), 3),
                record(Some(5), 0),
                record(None, 7),
                record(Some(5), 0),
            ]
        })
        .join()
        .unwrap();
        let counts = evidence.map(|evidence| {
            evidence.spans.map(|batch| {
                batch
                    .rows
                    .iter()
                    .filter(|row| row.stage == "encode_counters")
                    .filter_map(|row| row.detail.clone())
                    .map(|detail| detail.split(' ').next().unwrap_or_default().to_owned())
                    .collect::<Vec<_>>()
            })
        });
        let row = |count: u64| Some(vec![format!("operations_validated={count}")]);
        assert_eq!(counts, [row(3), row(0), None, row(0)]);
    }
}
