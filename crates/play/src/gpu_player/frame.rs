//! The per-frame path of [`PlayerGpu`]: building a frame's offscreen operations and either
//! running them on the player's own submission or handing them to the viewer.

use std::time::Instant;

use worldrunner_disunity_runtime::DisunityHost;
use worldrunner_render_program::offscreen::PendingOffscreen;
use worldrunner_render_program::unity::offscreen::{OffscreenOperations, PendingImage, Refusal};

use super::{GpuWorkReport, PlayerGpu};
use crate::offscreen::{
    AdaptStep, Assets, AuthoredProducerRequest, BuiltOperations, FrameBuild, FrameWork,
    ProducerDiagnostic, Settling, UiBatch, UiFrame,
};
use crate::target_read::{Finished, finish, refuse};
use crate::{PlayError, TargetRead};

#[cfg(not(test))]
type FrameHost = DisunityHost;
#[cfg(test)]
type FrameHost = dyn TestFrameHost;

// Keep the maintained frame path intact for synthetic Rust input without booting the CLR.
#[cfg(test)]
pub(crate) trait TestFrameHost: Assets {
    fn graphics_snapshot(
        &mut self,
    ) -> Result<worldrunner_world_simulation::graphics::GraphicsSnapshot, PlayError>;

    fn flush_pending_dispatches(&mut self) -> Result<(), PlayError>;
}

#[cfg(test)]
impl TestFrameHost for DisunityHost {
    fn graphics_snapshot(
        &mut self,
    ) -> Result<worldrunner_world_simulation::graphics::GraphicsSnapshot, PlayError> {
        Ok(DisunityHost::graphics_snapshot(self)?)
    }

    fn flush_pending_dispatches(&mut self) -> Result<(), PlayError> {
        Ok(DisunityHost::flush_pending_dispatches(self)?)
    }
}

type TerminalFrame<D> = (PendingOffscreen, PendingImage, D);

#[derive(Clone, Copy)]
struct FrameReads<'a> {
    reads: &'a [TargetRead],
    labels: &'a [(usize, String)],
    origin: Option<&'a crate::offscreen::raster_origin::OriginContext>,
    candidates: &'a [(worldrunner_render_program::ids::TextureId, wgpu::Texture)],
}

#[derive(Clone, Copy)]
enum Capture<'a> {
    None,
    Terminal(Option<&'a AuthoredProducerRequest>),
}

/// How a frame's operations leave the player.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Delivery {
    /// The player records, submits and waits for them on its own.
    Submit,
    /// The viewer runs them in its next frame.
    Viewer,
}

impl Delivery {
    /// How the frame's reclaiming gets the GPU to finish with the storage it gives back. The
    /// viewer's submissions are not the player's to wait for.
    fn settling(self) -> Settling {
        match self {
            Self::Submit => Settling::Wait,
            Self::Viewer => Settling::Poll,
        }
    }
}

impl PlayerGpu {
    /// Builds an adapted frame on the build thread and waits for it. The host's lock must be free.
    fn build_on_worker(&self, step: AdaptStep) -> Result<FrameBuild, Refusal> {
        match step {
            AdaptStep::Done(built) => Ok(*built),
            AdaptStep::Build(pending) => self.builder.run(pending),
        }
    }

    /// Takes the frame's snapshot and runs its offscreen work: records it, submits it and waits
    /// for it on the player's own. A frame with none returns at once and leaves the device alone.
    ///
    /// # Errors
    /// Fails when the host cannot give the snapshot. Work the GPU refuses is counted in the
    /// report, not an error here: the player goes on without it, and a headless run ends at it
    /// through `take_refusal`.
    pub fn frame(&self, host: &mut DisunityHost) -> Result<(), PlayError> {
        self.frame_with(host, Delivery::Submit, None, Capture::None)
            .map(drop)
    }

    /// Builds the first retained packet with one terminal copy of Play's raw screen color.
    /// The viewer owns admission and submission. The staging image alone does not prove that
    /// the viewer ran this packet; a newer packet can replace it before encoding.
    ///
    /// # Errors
    /// Fails if a compute dispatch is pending, since only a flush runs one and a flush would take
    /// the work the packet must hold. Fails too if the snapshot or first build is refused, the
    /// packet is empty, or it cannot export the written screen as the viewer's game screen.
    pub fn frame_for_viewer_with_terminal(
        &self,
        host: &mut DisunityHost,
        ui: Option<&UiFrame>,
    ) -> Result<(PendingOffscreen, PendingImage), PlayError> {
        let (pending, image, _) = self.terminal_frame(host, ui, None)?;
        Ok((pending, image))
    }

    /// Builds the terminal packet with a diagnostic for one original host work item.
    /// A successful observation settles only on checked admission of this packet.
    #[cfg(feature = "test-support")]
    pub(crate) fn frame_for_viewer_with_terminal_producer(
        &self,
        host: &mut DisunityHost,
        ui: Option<&UiFrame>,
        request: &AuthoredProducerRequest,
    ) -> Result<TerminalFrame<Option<ProducerDiagnostic>>, PlayError> {
        self.terminal_frame(host, ui, Some(request))
    }

    fn terminal_frame(
        &self,
        host: &mut DisunityHost,
        ui: Option<&UiFrame>,
        request: Option<&AuthoredProducerRequest>,
    ) -> Result<TerminalFrame<Option<ProducerDiagnostic>>, PlayError> {
        if host.has_pending_dispatch()? {
            return Err(PlayError::Invalid(
                "terminal frame has a pending dispatch, which its packet cannot run".into(),
            ));
        }
        let BuiltOperations {
            mut operations,
            diagnostic,
        } = self
            .frame_with(host, Delivery::Viewer, ui, Capture::Terminal(request))?
            .ok_or_else(|| PlayError::Invalid("terminal frame has no offscreen packet".into()))?;
        let image = operations.take_terminal_image().ok_or_else(|| {
            PlayError::Invalid("terminal packet has no staged screen image".into())
        })?;
        Ok((operations.into_pending(), image, diagnostic))
    }

    /// Takes the frame's snapshot and builds its offscreen work for the viewer, which admits it
    /// on its own recording and runs it in the one submission of its next frame. Nothing is
    /// submitted and nothing waits on the GPU here: storage the GPU has finished with is freed,
    /// and the rest goes when a later frame finds its submission complete.
    ///
    /// A pending compute dispatch is the exception. The host first flushes all the pending work,
    /// as a script's flush does, which waits for the render thread and the GPU. A flush that
    /// fails is counted in the report, and the frame goes on.
    ///
    /// Operations that draw into the screen name it as the viewer's game screen, so the frame that
    /// runs them shows the result; the texture is [`Self::game_screen`]. Nothing is read back for
    /// the window. Operations the viewer replaces before it renders never run, and the viewer
    /// counts only a screen it submitted a write to.
    ///
    /// `ui` is the work that draws the runs of UI draws a game's shader draws. It runs at the camera UI draw positions and the non-camera tail, into the layer atlas ([`Self::ui_layers`]), in the same operations.
    ///
    /// # Errors
    /// As [`Self::frame`].
    pub(crate) fn frame_for_viewer(
        &self,
        host: &mut FrameHost,
        ui: Option<&UiFrame>,
    ) -> Result<Option<PendingOffscreen>, PlayError> {
        self.flush_dispatches(host);
        self.frame_with(host, Delivery::Viewer, ui, Capture::None)
            .map(|built| built.map(|operations| operations.operations.into_pending()))
    }

    /// Flushes a pending dispatch before the frame borrows what the flush handler borrows. The
    /// handler counts the failures it returns; one it could not count, as after a panic, is
    /// counted here.
    fn flush_dispatches(&self, host: &mut FrameHost) {
        let counted = || self.report.borrow().errors.values().sum::<usize>();
        let before = counted();
        if let Err(error) = host.flush_pending_dispatches()
            && counted() == before
        {
            let mut report = self.report.borrow_mut();
            *report.errors.entry(error.to_string()).or_default() += 1;
        }
    }

    fn frame_with(
        &self,
        host: &mut FrameHost,
        delivery: Delivery,
        ui: Option<&UiFrame>,
        capture: Capture<'_>,
    ) -> Result<Option<BuiltOperations>, PlayError> {
        let prior_ui = self.flushed_ui.take();
        let snapshot = {
            let _phase = crate::update_timing::Profile::span("presentation_snapshot");
            let _span = worldrunner_scene_viewer::cpu_profile::CpuProfile::span("snapshot");
            host.graphics_snapshot()?
        };
        let host_work_count = snapshot.work.len();
        self.ui_atlas.set(None);
        self.begin(delivery);
        let reads = self.reads_due(delivery);
        if snapshot.work.is_empty() && ui.is_none() && !prior_ui.has_draws() {
            let mut report = self.report.borrow_mut();
            refuse(&reads, "the frame has no offscreen work").add_to(&mut report);
            // A flush earlier in the update may have drawn into the screen.
            self.note_drawn_screen(report.frames);
            report.frames += 1;
            return Ok(None);
        }
        let started = Instant::now();
        let mut report = self.report.borrow_mut();
        report.frames_with_work += 1;
        let host_assets: &dyn Assets = &*host;
        let ui_assets = ui.map(|ui| ui.assets(host_assets));
        let assets: &dyn Assets = ui_assets.as_ref().map_or(host_assets, |assets| assets);
        let settling = delivery.settling();
        let work = FrameWork {
            snapshot: &snapshot,
            ui,
            batch: UiBatch::Final(&prior_ui),
        };
        let adapted = match capture {
            Capture::None => self
                .host_checked()?
                .adapt_frame(work, assets, settling, &reads)
                .map_err(|refusal| Refusal::from(refusal.error)),
            Capture::Terminal(request) => self.host_checked()?.adapt_terminal_frame(
                work,
                assets,
                settling,
                request,
                host_work_count,
            ),
        };
        let built = adapted.and_then(|step| self.build_on_worker(step));
        if built.is_ok() {
            self.ui_atlas.set(ui.map(UiFrame::atlas_size));
        }
        report.keep_traces(self.host().drain_traces());
        let handed = self.process_build(
            &mut report,
            built,
            delivery,
            &reads,
            matches!(capture, Capture::Terminal(_)),
        );
        report.peak_runtime_bytes = self.host().peak_bytes();
        report.note_budget(&self.host());
        self.note_drawn_screen(report.frames);
        report.frame_time += started.elapsed();
        report.frames += 1;
        handed
    }

    /// The reads the run asked for of the frame that is about to be built. A window's frames are
    /// submitted by the viewer, which has no submission to wait for, so they are refused.
    fn reads_due(&self, delivery: Delivery) -> Vec<TargetRead> {
        let frame = self.report.borrow().frames;
        let due: Vec<TargetRead> = self
            .reads
            .borrow()
            .iter()
            .filter(|read| read.frame == frame)
            .cloned()
            .collect();
        if delivery == Delivery::Viewer && !due.is_empty() {
            let why = "a window's frames are submitted by the viewer";
            refuse(&due, why).add_to(&mut self.report.borrow_mut());
            return Vec::new();
        }
        due
    }

    /// What a frame does before it builds. For the viewer it frees the storage the GPU has
    /// finished with, without waiting for anything.
    fn begin(&self, delivery: Delivery) {
        if delivery == Delivery::Viewer {
            let _span = worldrunner_scene_viewer::cpu_profile::CpuProfile::span("offscreen_poll");
            self.host().collect_completed();
        }
    }

    fn process_build(
        &self,
        report: &mut GpuWorkReport,
        built: Result<FrameBuild, Refusal>,
        delivery: Delivery,
        reads: &[TargetRead],
        terminal: bool,
    ) -> Result<Option<BuiltOperations>, PlayError> {
        let FrameBuild {
            built: operations,
            report: frame_report,
            raster_candidates,
        } = match built {
            Ok(built) => built,
            Err(refusal) if terminal => return Err(PlayError::TerminalOffscreen(refusal)),
            Err(Refusal { error, .. }) => {
                refuse(reads, &format!("the frame did not build: {error}")).add_to(report);
                *report.errors.entry(error.to_string()).or_default() += 1;
                return Ok(None);
            }
        };
        report.add(&frame_report, "frame");
        let Some(BuiltOperations {
            mut operations,
            diagnostic,
        }) = operations
        else {
            refuse(reads, "the frame has no records").add_to(report);
            return Ok(None);
        };
        if terminal {
            if !self
                .host_checked()?
                .export_screen(&mut operations)
                .map_err(|error| PlayError::Invalid(error.to_string()))?
            {
                return Err(PlayError::Invalid(
                    "terminal packet does not export GAME_SCREEN".into(),
                ));
            }
            // Same handoff bookkeeping as the ordinary viewer route. No submit occurs here.
            self.host().frame_submitted();
            return Ok(Some(BuiltOperations {
                operations,
                diagnostic,
            }));
        }
        Ok(self
            .deliver(
                report,
                operations,
                delivery,
                FrameReads {
                    reads,
                    labels: &frame_report.reads,
                    origin: frame_report.raster_origin.as_ref(),
                    candidates: &raster_candidates,
                },
            )
            .map(|operations| BuiltOperations {
                operations,
                diagnostic: None,
            }))
    }

    /// Runs `operations` as `delivery` says. The viewer's are given back to its caller, with the
    /// screen exported from them when they write it. An export the operations refuse is counted
    /// and the operations still go: the viewer then has no write to count for the screen.
    ///
    /// `origin` is the selected raster origin and `candidates` the textures its records write,
    /// for the admitted report after the frame is admitted.
    fn deliver(
        &self,
        report: &mut GpuWorkReport,
        mut operations: OffscreenOperations,
        delivery: Delivery,
        frame_reads: FrameReads<'_>,
    ) -> Option<OffscreenOperations> {
        if delivery == Delivery::Viewer {
            if let Err(error) = self.host().export_screen(&mut operations) {
                *report.errors.entry(error.to_string()).or_default() += 1;
            }
            // The viewer runs them in the frame this update's capture waits for.
            self.host().frame_submitted();
            return Some(operations);
        }
        let submitted = Instant::now();
        let ran = self.run(operations, frame_reads);
        self.host().settle();
        if let Some(work) = report.work.last_mut() {
            work.phases.submit += submitted.elapsed();
        }
        match ran {
            Ok(finished) => finished.add_to(report),
            Err(message) => {
                refuse(
                    frame_reads.reads,
                    &format!("the frame did not run: {message}"),
                )
                .add_to(report);
                *report.errors.entry(message).or_default() += 1;
            }
        }
        None
    }

    /// Records the operations into a frame of their own, submits it and waits for it, then writes
    /// the files of the frame's reads.
    fn run(
        &self,
        mut operations: OffscreenOperations,
        frame_reads: FrameReads<'_>,
    ) -> Result<Finished, String> {
        let taps = operations.take_taps();
        let frame = self
            .authority
            .begin(&self.device)
            .map_err(|error| error.to_string())?;
        let external = frame_reads
            .origin
            .and_then(|_| operations.diagnostic_external_keys());
        let admitted = operations
            .admit(&frame)
            .map_err(|error| error.to_string())?;
        if let Some(context) = frame_reads.origin {
            crate::offscreen::raster_origin::report_admitted(
                &admitted,
                context,
                frame_reads.candidates,
                external.as_deref(),
            );
        }
        let prepared = admitted
            .prepare_authored(frame)
            .map_err(|error| error.to_string())?;
        let submission = prepared
            .submit()
            .and_then(|submitted| submitted.index())
            .map_err(|error| error.to_string())?;
        self.host().frame_submitted();
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            })
            .map_err(|error| error.to_string())?;
        let missing =
            "the build left out records of the frame and built it again without the reads";
        Ok(finish(
            frame_reads.reads,
            frame_reads.labels,
            taps,
            &self.device,
            missing,
        ))
    }
}
