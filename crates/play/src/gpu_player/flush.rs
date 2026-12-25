//! The synchronous prefix of a player frame, preserving possible camera UI placement.

use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use worldrunner_disunity_runtime::{DisunityHost, GpuFlush};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_scene_viewer::RenderDrain;

use super::{GpuWorkReport, PlayerGpu, lock_host};
use crate::PlayError;
use crate::offscreen::{BuildWorker, OffscreenHost, UiBatch, UiProgress};

impl PlayerGpu {
    /// Registers the flush handler for the current and subsequent worlds. A retained caller
    /// tracks list sites for final presentation; headless work only executes the host commands.
    pub fn install(&self, host: &mut DisunityHost, retained: bool) -> Result<(), PlayError> {
        let offscreen = Arc::clone(&self.offscreen);
        let builder = Rc::clone(&self.builder);
        let report = Rc::clone(&self.report);
        let progress = Rc::clone(&self.flushed_ui);
        let render_drain = Rc::clone(&self.render_drain);
        let authority = self.authority.clone();
        host.set_gpu_flush(Box::new(move |flush| {
            // Taken out of the slot so a drain that sets a new one cannot find it borrowed.
            let drain = render_drain.borrow().clone();
            run(
                flush,
                FlushGpu {
                    offscreen: &offscreen,
                    builder: &builder,
                    drain: &drain,
                    authority: &authority,
                },
                &mut report.borrow_mut(),
                retained.then(|| progress.borrow_mut()).as_deref_mut(),
            )
        }))?;
        Ok(())
    }
}

/// The host a flush adapts on, the thread it is built on, and the render thread it waits for.
#[derive(Clone, Copy)]
struct FlushGpu<'a> {
    offscreen: &'a Mutex<OffscreenHost>,
    builder: &'a BuildWorker,
    drain: &'a RenderDrain,
    authority: &'a SubmissionAuthority,
}

fn run(
    flush: &mut GpuFlush<'_>,
    gpu: FlushGpu<'_>,
    report: &mut GpuWorkReport,
    progress: Option<&mut UiProgress>,
) -> Result<(), String> {
    let _span = crate::update_timing::Profile::span("sync_drain");
    let started = Instant::now();
    let mut next = progress.as_deref().cloned();
    let outcome = sync_render_drain(gpu.drain, gpu.authority)
        .and_then(|()| execute(flush, gpu, next.as_mut()));
    let mut guard = lock_host(gpu.offscreen).map_err(|error| error.to_string())?;
    let offscreen = &mut *guard;
    report.keep_traces(offscreen.drain_traces());
    report.flushes += 1;
    report.flush_time += started.elapsed();
    report.peak_live_bytes = report.peak_live_bytes.max(offscreen.live_bytes());
    report.peak_runtime_bytes = offscreen.peak_bytes();
    report.note_budget(offscreen);
    let outcome = outcome.inspect_err(|message| {
        *report.errors.entry(message.clone()).or_default() += 1;
    });
    if let Ok(done) = &outcome {
        report.add(&done.report, "flush");
    }
    // The end-of-run report may never print when a harness stops the run, so a long load says
    // where the budget went as it goes.
    let progress_line = report.budget_progress(
        offscreen.viewer_bytes(),
        offscreen.live_bytes(),
        Instant::now(),
    );
    if let Some(line) = progress_line {
        eprintln!("[gpu] {line}");
    }
    let outcome = outcome?;
    report.buffers_written += outcome.writes.len();
    report.nonzero_values += outcome
        .writes
        .iter()
        .flat_map(|write| write.bytes.chunks_exact(4))
        .filter(|word| word.iter().any(|byte| *byte != 0))
        .count();
    {
        let _span = crate::update_timing::Profile::span("apply_cpu_results");
        outcome.apply(flush).inspect_err(|message| {
            *report.errors.entry(message.clone()).or_default() += 1;
        })?;
    }
    if let Some((progress, next)) = progress.zip(next) {
        *progress = next;
    }
    Ok(())
}

/// Waits for the render thread to finish every packet sent so far, then for the submissions made
/// through the shared authority, so the flush neither meets a frame still preparing nor reads what
/// the previous frame has yet to write. With no render thread the flush runs as it always has: the
/// frames it could meet were prepared on this thread before it.
fn sync_render_drain(drain: &RenderDrain, authority: &SubmissionAuthority) -> Result<(), String> {
    if !drain.is_attached() {
        return Ok(());
    }
    let _span = crate::update_timing::Profile::span("sync_render_drain");
    drain
        .drain()
        .map_err(|error| format!("render thread drain failed: {error}"))?;
    authority
        .wait_submitted()
        .map_err(|error| format!("waiting for submitted work failed: {error}"))
}

/// Adapts the flush on this thread and builds, submits and reads it back on the build thread.
fn execute(
    flush: &mut GpuFlush<'_>,
    gpu: FlushGpu<'_>,
    progress: Option<&mut UiProgress>,
) -> Result<crate::offscreen::FlushOutcome, String> {
    let snapshot = {
        let _span = crate::update_timing::Profile::span("sync_snapshot");
        flush.snapshot().map_err(|error| error.to_string())?
    };
    crate::update_timing::Profile::detail("sync_reason", || {
        let pixels = snapshot
            .work
            .iter()
            .filter(|record| {
                matches!(
                    record,
                    worldrunner_world_simulation::graphics::OffscreenWork::ReadPixels { .. }
                )
            })
            .count();
        format!("records={} pixel_reads={pixels}", snapshot.work.len())
    });
    let batch = progress.map_or(UiBatch::Whole, UiBatch::Prefix);
    let pending = lock_host(gpu.offscreen)
        .map_err(|error| error.to_string())?
        .adapt_flush(snapshot, batch, flush);
    gpu.builder
        .run_flush(pending)
        .map_err(|error| error.to_string())
}
