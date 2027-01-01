//! The player's GPU work: the frame path and the synchronous flush.
//!
//! [`OffscreenHost`] keeps what both paths share: the program runtime and its arena, the
//! offscreen state, and the adapters that load shaders, meshes, textures and compute kernels once.
//!
//! * [`OffscreenHost::frame`] adapts and builds a snapshot's records for the scene to encode
//!   before its own passes. Dispatches are not part of it. A window flushes a world whose pending
//!   work holds one before it takes the frame's snapshot, which waits for the render thread and
//!   the GPU as a script's flush does. A headless frame counts a pending dispatch and leaves it
//!   out.
//!   The game buffers its materials bind are updated first, through the pool shared with flushes.
//! * [`OffscreenHost::flush`] runs a snapshot's work to completion before it returns. It follows
//!   the records in call order, offscreen records and dispatches alike. Each run of records is
//!   built, recorded and submitted, then the dispatch that follows it is recorded and submitted
//!   with it. The last dispatch's submission also copies back the compute buffers the dispatches
//!   bound, or a submission of its own does when that one cannot take the copies, and the call
//!   waits for it. The buffers whose bytes changed come out as
//!   [`BufferWrite`]s for the world to take with [`BufferSink`]. The compute buffers the
//!   materials of the work bind are uploaded before the first run is built, and a dispatch that
//!   binds one of them shares its upload.
//!
//! A pixel read is placed like a dispatch: the records before it are submitted with a copy of the
//! render texture recorded last, and the copy's rectangle comes out as a [`PixelAnswer`] for the
//! world to take with [`BufferSink`] (see the `pixels` module).
//!
//! Each run of records is its own submission because the buffer a run's constants share is
//! rewritten for the next run, and a submission fixes what its commands read. A run that would
//! plan more draws than the host's [draw budget](DRAW_BUDGET) is built and submitted in parts,
//! each submission of its own, so the draws one part planned are dropped before the next is
//! planned.

use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::offscreen::ExportWriter;
use worldrunner_render_program::runtime::{ProgramArena, ProgramRuntime, TextureHandle};
use worldrunner_render_program::unity::offscreen::{
    CameraDraws, ListDraws, OffscreenError, OffscreenOperations, OffscreenState, Refusal,
};
use worldrunner_world_simulation::graphics::ComputeBufferId;

use super::adapter::{AdaptInputs, BuiltOperations, Gpu, OffscreenAdapter, Settling};
use super::assets::Assets;
use super::compute::{ComputeAdapter, DispatchTrace, Prepared};
use super::frame::Adapted;
use super::frame::{ProducerSelection, Reclaimed, Report};
use super::game_buffers::GpuBuffers;
use super::ids;
use super::pixels::{self, Copied, PixelAnswer, Wanted};
use super::probe::{BeforeDispatch, Probe};
#[cfg(test)]
use super::screen::ScreenImage;
use super::settle::wait_and_collect;
use super::sink::BufferSink;
use super::trace::WorkTrace;
use super::{AuthoredProducerRequest, FrameWork};

#[cfg(test)]
mod budget_submission;
mod build_steps;
pub(crate) use build_steps::AdaptStep;
pub(crate) use build_steps::PendingBuild;
pub(crate) use synchronous::PendingFlush;
mod parts;
mod screen_view;
mod submission;
mod synchronous;
mod ui_read;

pub use ui_read::UiRead;

/// The most draws one build of a flush plans unless the host sets another.
///
/// A planned draw holds its constants, its bindings and its texture views until the build that
/// planned it is submitted, about 13 KB of memory for a draw of a game that binds several
/// textures. A frame of hundreds of camera renders of thousands of draws each would hold every
/// one of them at once. A flush plans this many, submits them and drops them before it plans
/// more: 16,384 draws take about 200 MB, and a part is large enough that the cost of one more
/// submission is small against what it draws.
pub const DRAW_BUDGET: usize = 16_384;

/// Why a flush stopped. The world logs it once and the read that asked for the flush returns the
/// contents the CPU holds.
#[derive(Debug, thiserror::Error)]
pub enum FlushError {
    #[error("the offscreen operations were refused: {0}")]
    Offscreen(#[from] OffscreenError),
    #[error("the GPU work failed: {0}")]
    Program(#[from] ProgramError),
}

/// A compute buffer whose contents a dispatch changed, with all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferWrite {
    pub id: ComputeBufferId,
    pub bytes: Vec<u8>,
}

/// What a flush did.
#[derive(Debug, Default)]
pub struct FlushOutcome {
    pub writes: Vec<BufferWrite>,
    /// The answers to the pixel reads the flush made, in call order.
    pub pixels: Vec<PixelAnswer>,
    pub report: Report,
}

impl FlushOutcome {
    /// Gives every write and every pixel answer to `sink`.
    ///
    /// # Errors
    /// Fails with the first write the sink refuses.
    pub fn apply(&self, sink: &mut impl BufferSink) -> Result<(), String> {
        self.writes
            .iter()
            .try_for_each(|write| sink.write(write.id, 0, &write.bytes))?;
        self.pixels
            .iter()
            .try_for_each(|answer| sink.write_pixels(answer.request, &answer.rgba))
    }
}

/// What one submission of a flush left to resolve: the probe's second read, the copy a pixel read
/// wanted (or why it could not be made), the copies of the bound buffers and the submission they
/// wait for.
#[derive(Default)]
struct Submitted {
    before: Option<BeforeDispatch>,
    read: Option<Result<Copied, String>>,
    buffers: Option<submission::BufferReads>,
    submission: Option<wgpu::SubmissionIndex>,
}

impl Submitted {
    fn resolve(
        self,
        device: &wgpu::Device,
        report: &mut Report,
        pixels: &mut Vec<PixelAnswer>,
        dispatched: bool,
        probe: Option<Probe>,
    ) {
        let Self {
            before,
            read,
            submission,
            ..
        } = self;
        match (read, &submission) {
            (Some(Ok(copy)), Some(submission)) => match copy.resolve(submission) {
                Ok(answer) => {
                    report.pixel_reads += 1;
                    pixels.push(answer);
                }
                Err(reason) => refuse_read(report, reason),
            },
            (Some(Err(reason)), _) => refuse_read(report, &reason),
            _ => {}
        }
        if dispatched && let Some(trace) = report.traces.last_mut() {
            "ran".clone_into(&mut trace.outcome);
            *report
                .census
                .entry("dispatches ran".to_owned())
                .or_default() += 1;
            if let (Some(probe), Some(before), Some(submission)) = (probe, before, &submission) {
                probe.resolve(before, submission, device, trace);
            }
        }
    }
}

/// Counts a pixel read left unanswered.
fn refuse_read(report: &mut Report, reason: &str) {
    *report
        .pixel_reads_refused
        .entry(reason.to_owned())
        .or_default() += 1;
}

fn raster_color_ids(
    record: &worldrunner_render_program::unity::offscreen::frame::Record,
    ids: &mut std::collections::BTreeSet<worldrunner_render_program::ids::TextureId>,
) {
    use worldrunner_render_program::unity::offscreen::frame::Record;
    match record {
        Record::CameraRender { target, .. }
        | Record::Blit { target, .. }
        | Record::CopyTexture { target, .. }
        | Record::CopyTextureRegion { target, .. } => {
            ids.insert(*target);
        }
        Record::Clear { target, .. } => {
            ids.extend(target.colors.iter().map(|attachment| attachment.texture));
        }
        Record::Draws(list) => {
            ids.extend(
                list.target
                    .colors
                    .iter()
                    .map(|attachment| attachment.texture),
            );
        }
        Record::Procedural(draw) => {
            ids.extend(
                draw.target
                    .colors
                    .iter()
                    .map(|attachment| attachment.texture),
            );
        }
        Record::GenerateMips { .. } | Record::Globals(_) => {}
    }
}

pub(crate) struct FrameBuild {
    pub(crate) built: Option<BuiltOperations>,
    pub(crate) report: Report,
    pub(crate) raster_candidates: Vec<(worldrunner_render_program::ids::TextureId, wgpu::Texture)>,
}

#[derive(Clone, Copy)]
enum FrameGoal<'a> {
    Ordinary(&'a [crate::TargetRead]),
    Terminal(Option<ProducerSelection<'a>>),
}

/// The player's side of a device: its runtime, arena, state and adapters.
pub struct OffscreenHost {
    runtime: ProgramRuntime,
    arena: ProgramArena,
    state: OffscreenState,
    adapter: OffscreenAdapter,
    compute: ComputeAdapter,
    traces: Vec<WorkTrace>,
    game_buffers: GpuBuffers,
    /// Whether submitted work has drawn into the screen's colour since it was last read back.
    screen_written: bool,
    /// Whether the last `frame`'s operations draw into the screen; counted once submitted.
    frame_writes_screen: bool,
    /// The allocation last written by a submitted flush. A handle does not keep it alive.
    screen_flushed: Option<(TextureHandle, u64, ExportWriter)>,
    /// The most draws a build plans before the flush submits them and plans the next (see
    /// [`set_draw_budget`](Self::set_draw_budget)).
    draw_budget: usize,
    /// Whether synchronous dispatches collect their diagnostic probe.
    dispatch_probe: bool,
    /// The thread the last frame was built on.
    #[cfg(test)]
    pub(crate) built_on: Option<std::thread::ThreadId>,
}

impl OffscreenHost {
    /// Start one buffer pool update per snapshot so materials, batches and indirect draws
    /// use the same handles as any dispatch that follows in this flush.
    fn adapt_material_work(
        &mut self,
        work: FrameWork<'_>,
        assets: &dyn Assets,
        probe: bool,
        settling: Settling,
        producer: Option<ProducerSelection<'_>>,
    ) -> Adapted {
        let uploaded = {
            let _span = crate::update_timing::Profile::span("material_uploads");
            self.game_buffers
                .upload_material_buffers(&mut self.runtime, work.snapshot)
        };
        let mut gpu = Gpu {
            state: &mut self.state,
            runtime: &mut self.runtime,
        };
        let mut adapted = self.adapter.adapt_frame(
            work,
            assets,
            &mut gpu,
            AdaptInputs {
                probe,
                buffers: &uploaded.handles,
                settling,
                producer,
            },
        );
        adapted
            .report
            .count_many("materialbuffer:BufferUpload", uploaded.refused);
        adapted
    }

    pub(crate) fn startup_shader_times(&self) -> [std::time::Duration; 3] {
        let [modules, pipelines] = self.runtime.shader_build_times();
        [
            self.adapter.shader_decode + self.compute.shader_decode,
            modules,
            pipelines,
        ]
    }

    /// Bytes of GPU storage the runtime may hold.
    #[must_use]
    pub fn storage_budget(&self) -> u64 {
        self.runtime.budget().0
    }

    /// The bytes of the shared device's budget that the viewer holds, which Play's runtime does
    /// not hold itself and cannot give back.
    #[must_use]
    pub fn viewer_bytes(&self) -> u64 {
        self.runtime.viewer_bytes()
    }

    #[cfg(test)]
    pub(crate) fn dispatch_probe(&self) -> bool {
        self.dispatch_probe
    }

    #[cfg(test)]
    pub(crate) fn has_probe_scratch(
        &self,
        texture: worldrunner_render_program::ids::TextureId,
    ) -> bool {
        self.state
            .texture_handle(ids::probe_scratch(texture))
            .is_some()
    }

    /// The most bytes of GPU storage the runtime has held at once.
    #[must_use]
    pub fn peak_bytes(&self) -> u64 {
        self.runtime.peak_bytes()
    }

    #[cfg(test)]
    pub(crate) fn test_runtime_stats(&self) -> worldrunner_render_program::runtime::RuntimeStats {
        self.runtime.stats()
    }

    /// Bytes of GPU storage the runtime holds now: the render textures and uploads it keeps, and
    /// storage released but possibly still in use.
    #[must_use]
    pub fn live_bytes(&self) -> u64 {
        self.runtime.live_bytes()
    }

    #[cfg(test)]
    pub(crate) fn game_buffer(
        &self,
        id: ComputeBufferId,
    ) -> Option<worldrunner_render_program::runtime::BufferHandle> {
        self.game_buffers.handle(id)
    }

    #[cfg(test)]
    pub(crate) fn game_buffer_uploads(&self) -> [usize; 2] {
        self.game_buffers.uploads
    }

    /// The buffers and bytes the last flush staged for readback.
    #[cfg(test)]
    pub(crate) fn game_buffer_readbacks(&self) -> [usize; 2] {
        self.game_buffers.readbacks
    }

    /// The authority the runtime records and submits through.
    #[cfg(test)]
    pub(crate) fn authority(&self) -> &worldrunner_render_gpu::submission::SubmissionAuthority {
        self.runtime.authority()
    }

    #[must_use]
    pub fn new(
        runtime: ProgramRuntime,
        arena: ProgramArena,
        adapter: OffscreenAdapter,
        compute: ComputeAdapter,
    ) -> Self {
        let state = OffscreenState::new(&runtime);
        Self {
            runtime,
            arena,
            state,
            adapter,
            compute,
            traces: Vec::new(),
            screen_written: false,
            frame_writes_screen: false,
            screen_flushed: None,
            game_buffers: GpuBuffers::default(),
            draw_budget: DRAW_BUDGET,
            dispatch_probe: false,
            #[cfg(test)]
            built_on: None,
        }
    }

    #[cfg(test)]
    pub(super) fn set_test_adapter(&mut self, adapter: OffscreenAdapter) {
        self.adapter = adapter;
    }

    /// Sets the most draws a flush plans in one build. A run of records that would plan more is
    /// built, submitted and dropped in parts, in record order.
    pub fn set_draw_budget(&mut self, draws: usize) {
        self.draw_budget = draws;
    }

    /// Sets whether synchronous dispatches collect diagnostic probe results.
    pub fn set_dispatch_probe(&mut self, enabled: bool) {
        self.dispatch_probe = enabled;
    }

    /// Sets the size of the screen a `CameraTarget` with no camera texture draws into, or takes
    /// the screen away with `None`. The next frame or flush that names it makes it at the new
    /// size, empty. Taking the screen away gives back its storage and forgets what was written
    /// to it, so nothing of it is read afterwards.
    pub fn set_screen(&mut self, size: Option<[u32; 2]>) {
        self.adapter.set_screen(size);
        if size.is_some() {
            return;
        }
        self.screen_written = false;
        self.frame_writes_screen = false;
        self.screen_flushed = None;
        let screen = ids::screen_color();
        if self
            .state
            .release_render_texture(&mut self.runtime, screen)
            .is_some()
        {
            self.settle();
        }
    }

    /// Whether work has drawn into the screen since the last
    /// [`take_screen_written`](Self::take_screen_written).
    #[must_use]
    pub fn screen_written(&self) -> bool {
        self.screen_written
    }

    /// Whether work has drawn into the screen since the last call, which starts the count again.
    pub fn take_screen_written(&mut self) -> bool {
        std::mem::take(&mut self.screen_written)
    }

    /// Tells the host that the operations the last [`frame`](Self::frame) gave were submitted, or
    /// handed to the viewer, which runs them before anything reads the screen, so the screen
    /// holds what they drew.
    pub fn frame_submitted(&mut self) {
        self.screen_written |= std::mem::take(&mut self.frame_writes_screen);
    }

    /// Reads the screen back: the image the screen holds now, which `frame` numbers. Tests read
    /// what draws left in the screen with it; a run shows the screen from its texture. The copy is
    /// submitted and waited for on its own, after every submission before it. A refusal is the
    /// reason, for the caller to count (see the `screen` module), and leaves the screen marked as
    /// written.
    ///
    /// # Errors
    /// Fails with the reason when the screen has no storage, the copy cannot be made or read, or
    /// the screen is not four 8-bit channels.
    #[cfg(test)]
    pub fn read_screen(&mut self, frame: u64) -> Result<ScreenImage, String> {
        // The frame that stages the copy is not begun yet, so storage can still be released.
        self.make_room_to_read(ids::screen_color(), None);
        let handle = self
            .state
            .texture_handle(ids::screen_color())
            .ok_or(pixels::REFUSED_NO_TEXTURE)?;
        let authority = self.runtime.authority().clone();
        let device = self.runtime.device().clone();
        let mut encoder = authority
            .begin(&device)
            .map_err(|error| ProgramError::from(error).to_string())?;
        let copy = self
            .runtime
            .read_texture(&mut encoder, handle)
            .map_err(|error| pixels::no_copy(&error))?;
        let submission = encoder
            .finish()
            .submit()
            .and_then(|submitted| submitted.index())
            .map_err(|error| ProgramError::from(error).to_string())?;
        let image = copy
            .resolve(submission)
            .map_err(|_| pixels::REFUSED_NOT_READ)?;
        let screen = ScreenImage::from_gpu_rows(&image, frame)?;
        self.take_screen_written();
        Ok(screen)
    }

    /// The traces of the frames and flushes since the last call, in order, whether they were
    /// refused or not.
    pub fn drain_traces(&mut self) -> std::vec::Drain<'_, WorkTrace> {
        self.traces.drain(..)
    }

    /// Notes one piece of work: its report's counts, the time its adaptation took and the bytes
    /// the runtime held before it and holds now.
    fn note(
        &mut self,
        kind: &'static str,
        live_before: u64,
        report: &Report,
        error: Option<String>,
    ) {
        self.traces.push(WorkTrace {
            kind,
            records: report.records,
            built: report.built,
            camera_renders: report.camera_draws.len() + report.list_draws.len(),
            drawn: report.camera_draws.iter().map(|c| c.drawn).sum::<usize>()
                + report.list_draws.iter().map(|l| l.drawn).sum::<usize>(),
            left_out: report
                .camera_draws
                .iter()
                .map(CameraDraws::left_out)
                .sum::<usize>()
                + report
                    .list_draws
                    .iter()
                    .map(ListDraws::left_out)
                    .sum::<usize>(),
            live_before,
            live_after: self.runtime.live_bytes(),
            reclaimed: report.reclaimed,
            phases: report.phases,
            error,
        });
    }

    /// Sets the most bytes one buffer of the frame's constants may hold. A frame with more is
    /// uploaded in several buffers.
    pub fn set_constants_limit(&mut self, bytes: u64) {
        self.state.set_constants_limit(bytes);
    }

    /// Sets the most bytes all of a frame's constants may take together.
    pub fn set_constants_total_limit(&mut self, bytes: u64) {
        self.state.set_constants_total_limit(bytes);
    }

    /// The runtime, for a caller that draws with the same device.
    pub fn runtime_mut(&mut self) -> &mut ProgramRuntime {
        &mut self.runtime
    }

    /// Adapts and builds the records of `snapshot` for the scene's next frame. A frame with no
    /// records gives `None`. `settling` is the way giving storage back for the frame's room gets
    /// the GPU to finish with it. A frame the viewer submits later uses [`Settling::Poll`], which
    /// collects what the GPU has finished and never waits for the viewer's submission.
    ///
    /// # Errors
    /// Fails with the error of the records that are left when they still do not build together.
    #[cfg(test)]
    pub(crate) fn frame(
        &mut self,
        work: FrameWork<'_>,
        assets: &dyn Assets,
        settling: Settling,
        reads: &[crate::TargetRead],
    ) -> Result<FrameBuild, OffscreenError> {
        self.build_frame(work, assets, settling, FrameGoal::Ordinary(reads))
            .map_err(|refusal| refusal.error)
    }

    /// Adapts the records of `snapshot` for the scene's next frame, up to the build the player's
    /// build thread runs ([`BuildWorker`](super::build_worker::BuildWorker)).
    ///
    /// # Errors
    /// Fails when the frame cannot be adapted.
    pub(crate) fn adapt_frame(
        &mut self,
        work: FrameWork<'_>,
        assets: &dyn Assets,
        settling: Settling,
        reads: &[crate::TargetRead],
    ) -> Result<AdaptStep, Refusal> {
        self.adapt_for_build(work, assets, settling, FrameGoal::Ordinary(reads))
    }

    /// Adapts a terminal frame, up to the build the player's build thread runs.
    ///
    /// # Errors
    /// Fails when the frame cannot be adapted.
    pub(crate) fn adapt_terminal_frame(
        &mut self,
        work: FrameWork<'_>,
        assets: &dyn Assets,
        settling: Settling,
        request: Option<&AuthoredProducerRequest>,
        host_work_count: usize,
    ) -> Result<AdaptStep, Refusal> {
        let goal = FrameGoal::Terminal(request.map(|request| (request, host_work_count)));
        self.adapt_for_build(work, assets, settling, goal)
    }

    /// Adapts and builds a frame on the calling thread, for tests of the host alone.
    #[cfg(test)]
    fn build_frame(
        &mut self,
        work: FrameWork<'_>,
        assets: &dyn Assets,
        settling: Settling,
        goal: FrameGoal<'_>,
    ) -> Result<FrameBuild, Refusal> {
        match self.adapt_for_build(work, assets, settling, goal)? {
            AdaptStep::Done(built) => Ok(*built),
            AdaptStep::Build(pending) => self.build_pending(pending),
        }
    }

    /// Collects the render textures a selected frame's records write to, for the origin report
    /// that names them after admission: the ids the frame's records name as color targets, each
    /// resolved to the texture the state and the runtime hold for it. A frame with no selected
    /// origin, or one whose build failed, has no candidates.
    fn selected_raster_candidates(
        &self,
        adapted: &Adapted,
        built: &Result<BuiltOperations, Refusal>,
    ) -> Vec<(worldrunner_render_program::ids::TextureId, wgpu::Texture)> {
        if adapted.report.raster_origin.is_none() || built.is_err() {
            return Vec::new();
        }
        let mut ids = std::collections::BTreeSet::new();
        for record in &adapted.frame.records {
            raster_color_ids(record, &mut ids);
        }
        ids.into_iter()
            .filter_map(|id| {
                self.state
                    .texture_handle(id)
                    .and_then(|handle| self.runtime.gpu_texture(handle).ok())
                    .map(|texture| (id, texture))
            })
            .collect()
    }

    /// Finishes the build of a frame that is not empty: records the original ordinals of the
    /// selected origin, reports a refusal that loses the packet, notes the frame and gives its
    /// storage back, and assembles what the caller takes.
    fn finish_built_frame(
        &mut self,
        live_before: u64,
        mut adapted: Adapted,
        built: Result<BuiltOperations, Refusal>,
        raster_candidates: Vec<(worldrunner_render_program::ids::TextureId, wgpu::Texture)>,
    ) -> Result<FrameBuild, Refusal> {
        let built = built.and_then(|built| -> Result<_, Refusal> {
            let writes = built
                .operations
                .writes_contents(ids::screen_color(), 0, 0)?;
            Ok((built, writes))
        });
        if let (Some(context), Some(ordinals)) = (
            &mut adapted.report.raster_origin,
            adapted.record_ordinals.as_ref(),
        ) {
            context.ordinals.clone_from(ordinals);
        }
        if built.is_err()
            && let Some(context) = &adapted.report.raster_origin
        {
            super::raster_origin::report_unavailable(context.frame, "frame build was refused");
        }
        let error = built.as_ref().err().map(|r| r.error.to_string());
        self.note("frame", live_before, &adapted.report, error);
        self.frame_writes_screen = matches!(built, Ok((_, true)));
        let report = self.adapter.recycle_frame(adapted);
        Ok(FrameBuild {
            built: Some(built?.0),
            report,
            raster_candidates,
        })
    }

    /// Waits for the GPU to finish every submission so far and frees the storage released
    /// meanwhile. The runtime counts released storage against its budget until the GPU is done
    /// with it, so a host that does not wait lets the next piece of work allocate on top of the
    /// last one's temporaries.
    pub fn settle(&mut self) {
        let _span = crate::update_timing::Profile::span("settle");
        wait_and_collect(&self.runtime, ());
    }

    /// Frees the storage released meanwhile that the GPU has finished with, without waiting for
    /// anything. The viewer polls its shared submission authority before driving content; the
    /// offer frees only storage at or below that completion watermark.
    pub fn collect_completed(&mut self) {
        self.adapter.collect_ready(&self.runtime);
    }

    /// Gives back what the snapshot does not name when the budget has no room for the staging a
    /// read of `texture` takes, and tells what it gave back.
    fn make_room_to_read(
        &mut self,
        texture: worldrunner_render_program::ids::TextureId,
        region: Option<[u32; 4]>,
    ) -> Reclaimed {
        let Some(handle) = self.state.texture_handle(texture) else {
            return Reclaimed::default();
        };
        let Ok(bytes) = self.runtime.texture_readback_bytes(handle, region) else {
            return Reclaimed::default();
        };
        // A read waits for its own submission, which follows every other, so it can wait now.
        self.adapter
            .make_room_for(&mut self.state, &mut self.runtime, bytes, Settling::Wait)
    }
}
