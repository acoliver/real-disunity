//! The two halves of a frame build, cut so the build can run on its own thread.
//!
//! [`OffscreenHost::adapt_for_build`](super::OffscreenHost::adapt_for_build) maps the snapshot and
//! arranges the reads, then stops at the cut with a [`PendingBuild`] holding everything the build
//! half needs, all of it owned data. [`OffscreenHost::build_pending`](super::OffscreenHost::build_pending)
//! takes it from there: room, build, the origin's raster candidates, and the finished frame.

use worldrunner_render_program::unity::offscreen::{BuildKind, OffscreenError, Refusal};

use worldrunner_render_program::unity::offscreen::producer::AuthoredProducer;

use super::super::adapter::Settling;
use super::super::adapter::{
    AdaptInputs, BuiltOperations, Gpu, Reclaiming, build_for, build_terminal,
};
use super::super::frame::{AdaptProducerError, Adapted};
use super::super::taps;
use super::{FrameBuild, FrameGoal, FrameWork};
use crate::offscreen::assets::Assets;

/// What the build half of a frame needs, all of it owned, so it can be handed to another thread.
pub(crate) struct PendingBuild {
    live_before: u64,
    adapted: Adapted,
    settling: Settling,
    goal: BuildGoal,
}

/// Which build the pending frame gets.
enum BuildGoal {
    Ordinary,
    /// A terminal build, with the producer it selected if any.
    Terminal(Option<Result<AuthoredProducer, AdaptProducerError>>),
}

/// Where a frame stands at the cut: done already, or waiting for its build half.
pub(crate) enum AdaptStep {
    Done(Box<FrameBuild>),
    Build(Box<PendingBuild>),
}

impl super::OffscreenHost {
    /// Maps the snapshot, uploads the game's materials and arranges the reads. A frame with no
    /// records is done here: the cut leaves only the room, the build and the finish to
    /// [`build_pending`](Self::build_pending).
    ///
    /// # Errors
    /// Fails with the refusal of the UI work that could not be mapped.
    pub(super) fn adapt_for_build(
        &mut self,
        work: FrameWork<'_>,
        assets: &dyn Assets,
        settling: Settling,
        goal: FrameGoal<'_>,
    ) -> Result<AdaptStep, Refusal> {
        let (reads, producer) = match goal {
            FrameGoal::Ordinary(reads) => (reads, None),
            FrameGoal::Terminal(request) => (&[][..], request),
        };
        let live_before = self.runtime.live_bytes();
        let started = std::time::Instant::now();
        self.frame_writes_screen = false;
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
                probe: false,
                buffers: &uploaded.handles,
                settling,
                producer,
            },
        );
        adapted
            .report
            .count_many("materialbuffer:BufferUpload", uploaded.refused);
        adapted.report.phases.adapt = started.elapsed();
        if let Some(error) = adapted.ui_error.take() {
            let error = OffscreenError::Refused(error);
            self.note(
                "frame",
                live_before,
                &adapted.report,
                Some(error.to_string()),
            );
            self.adapter.recycle_frame(adapted);
            return Err(error.into());
        }
        taps::arrange(&mut adapted, reads);
        if adapted.frame.records.is_empty() {
            return Ok(self.empty_frame_build(live_before, adapted));
        }
        let goal = match goal {
            FrameGoal::Ordinary(_) => BuildGoal::Ordinary,
            FrameGoal::Terminal(_) => BuildGoal::Terminal(producer.and(adapted.authored_producer)),
        };
        Ok(AdaptStep::Build(Box::new(PendingBuild {
            live_before,
            adapted,
            settling,
            goal,
        })))
    }

    /// Notes and recycles an empty frame and gives back what the caller takes.
    fn empty_frame_build(&mut self, live_before: u64, adapted: Adapted) -> AdaptStep {
        if let Some(context) = &adapted.report.raster_origin {
            super::super::raster_origin::report_unavailable(
                context.frame,
                "the selected frame has no admitted packet",
            );
        }
        self.note("frame", live_before, &adapted.report, None);
        AdaptStep::Done(Box::new(FrameBuild {
            built: None,
            report: self.adapter.recycle_frame(adapted),
            raster_candidates: Vec::new(),
        }))
    }

    /// Builds a frame that [`adapt_for_build`](Self::adapt_for_build) left pending: makes room,
    /// builds the records, collects the origin's raster candidates and finishes the frame.
    ///
    /// # Errors
    /// Fails with the refusal of the build, which is noted before it is given back.
    pub(crate) fn build_pending(
        &mut self,
        pending: Box<PendingBuild>,
    ) -> Result<FrameBuild, Refusal> {
        #[cfg(test)]
        {
            self.built_on = Some(std::thread::current().id());
        }
        let PendingBuild {
            live_before,
            mut adapted,
            settling,
            goal,
        } = *pending;
        let reclaimed =
            self.adapter
                .make_room(&mut self.state, &mut self.runtime, &adapted.frame, settling);
        adapted.report.reclaimed.add(reclaimed);
        let built = match goal {
            BuildGoal::Terminal(selection) => build_terminal(
                &mut self.state,
                &mut self.runtime,
                &self.arena,
                &mut adapted,
                selection,
            ),
            BuildGoal::Ordinary => build_for(
                &mut self.state,
                &mut self.runtime,
                &self.arena,
                &mut adapted,
                BuildKind::Ordinary,
                0,
                Some(Reclaiming {
                    adapter: &mut self.adapter,
                    settling,
                }),
            )
            .map(|operations| BuiltOperations {
                operations,
                diagnostic: None,
            })
            .map_err(Refusal::from),
        };
        let raster_candidates = self.selected_raster_candidates(&adapted, &built);
        self.finish_built_frame(live_before, adapted, built, raster_candidates)
    }
}
