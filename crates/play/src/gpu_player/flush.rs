//! The synchronous prefix of a player frame, preserving possible camera UI placement.

use std::rc::Rc;
use std::time::Instant;

use worldrunner_disunity_runtime::{DisunityHost, GpuFlush};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_scene_viewer::RenderDrain;

use super::{GpuWorkReport, PlayerGpu};
use crate::PlayError;
use crate::offscreen::{FrameWork, OffscreenHost, UiBatch, UiProgress};

impl PlayerGpu {
    /// Registers the flush handler for the current and subsequent worlds. A retained caller
    /// tracks list sites for final presentation; headless work only executes the host commands.
    pub fn install(&self, host: &mut DisunityHost, retained: bool) -> Result<(), PlayError> {
        let offscreen = Rc::clone(&self.offscreen);
        let report = Rc::clone(&self.report);
        let progress = Rc::clone(&self.flushed_ui);
        let render_drain = Rc::clone(&self.render_drain);
        let authority = self.authority.clone();
        host.set_gpu_flush(Box::new(move |flush| {
            // Taken out of the slot so a drain that sets a new one cannot find it borrowed.
            let drain = render_drain.borrow().clone();
            run(
                flush,
                &drain,
                &authority,
                &mut offscreen.borrow_mut(),
                &mut report.borrow_mut(),
                retained.then(|| progress.borrow_mut()).as_deref_mut(),
            )
        }))?;
        Ok(())
    }
}

fn run(
    flush: &mut GpuFlush<'_>,
    drain: &RenderDrain,
    authority: &SubmissionAuthority,
    offscreen: &mut OffscreenHost,
    report: &mut GpuWorkReport,
    progress: Option<&mut UiProgress>,
) -> Result<(), String> {
    let _span = crate::update_timing::Profile::span("sync_drain");
    let started = Instant::now();
    let mut next = progress.as_deref().cloned();
    let outcome =
        sync_render_drain(drain, authority).and_then(|()| execute(flush, offscreen, next.as_mut()));
    report.keep_traces(offscreen.drain_traces());
    report.flushes += 1;
    report.flush_time += started.elapsed();
    report.peak_live_bytes = report.peak_live_bytes.max(offscreen.live_bytes());
    report.peak_runtime_bytes = offscreen.peak_bytes();
    let outcome = outcome.inspect_err(|message| {
        *report.errors.entry(message.clone()).or_default() += 1;
    })?;
    report.add(&outcome.report, "flush");
    report.buffers_written += outcome.writes.len();
    report.nonzero_values += outcome
        .writes
        .iter()
        .flat_map(|write| write.bytes.chunks_exact(4))
        .filter(|word| word.iter().any(|byte| *byte != 0))
        .count();
    {
        let _span = crate::update_timing::Profile::span("apply_cpu_results");
        outcome.apply(flush)?;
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

fn execute(
    flush: &mut GpuFlush<'_>,
    offscreen: &mut OffscreenHost,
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
    let work = FrameWork {
        snapshot: &snapshot,
        ui: None,
        batch: progress.map_or(UiBatch::Whole, UiBatch::Prefix),
    };
    offscreen
        .flush_work(work, flush)
        .map_err(|error| error.to_string())
}
