use super::{
    CpuProfile, FIRST_COVERAGE_TEXTURE, PlayError, PlayerRetainedDriver, RetainedHost, RetainedTick,
};
use crate::window_script::Turn;
use worldrunner_disunity_runtime::{PrepareProfile, PresentationExport};

impl PlayerRetainedDriver {
    /// Advances the game one frame and brings the viewer's scene to the frame it shows, unless a
    /// capture is outstanding, which holds the game, the lights, the UI and the camera as they
    /// were so the capture shows the frame that asked for it.
    pub(super) fn step(
        &mut self,
        viewer: &mut RetainedHost,
        tick: &RetainedTick,
    ) -> Result<(), PlayError> {
        self.retry_capture(viewer)?;
        let turn = self.script.next(tick);
        self.play_turn(viewer, &turn)
    }

    /// Asks again for a scheduled capture the viewer's refusal of its generation held back.
    pub(crate) fn retry_capture(&mut self, viewer: &mut RetainedHost) -> Result<(), PlayError> {
        self.script.retry_capture(viewer)
    }

    pub(crate) fn holding_for_capture(&self) -> Result<bool, PlayError> {
        self.check_waiting()?;
        Ok(self.script.holding())
    }

    pub(crate) fn step_session(
        &mut self,
        viewer: &mut RetainedHost,
        step: std::time::Duration,
    ) -> Result<(), PlayError> {
        let turn = self.script.scheduled_turn(step);
        self.play_turn(viewer, &turn)
    }

    fn play_turn(&mut self, viewer: &mut RetainedHost, turn: &Turn) -> Result<(), PlayError> {
        let &Turn::Advance { frame, .. } = turn else {
            return self.check_waiting();
        };
        CpuProfile::start_update(frame);
        let driver = CpuProfile::span("driver_step");
        self.resize_screen(viewer.size());
        self.host.set_screen(self.size[0], self.size[1])?;
        if let Some(start) = self.viewer_started.take() {
            crate::startup::report("viewer_startup", start.elapsed());
            crate::startup::before_update(&self.gpu, self.launch_start);
        }
        if self.update_phase_timers {
            self.host.profile_graphics_update(frame)?;
            self.host.begin_update_timings(frame);
        }
        let views = self.update_phase_timers.then(|| self.gpu.report().planner);
        let advanced = {
            let _span = CpuProfile::span("game_loop");
            self.script.advance(&mut self.host, turn)
        };
        if let Some(views) = views {
            self.host.report_update_timings()?;
            let now = self.gpu.report().planner;
            eprintln!(
                "[update-views] f{frame} created={} reused={}",
                now.views_created - views.views_created,
                now.views_reused - views.views_reused
            );
        }
        if frame == 0 {
            crate::startup::first_dispatch(&self.host);
        }
        advanced?;
        if frame == 30 {
            crate::startup::f30(self.launch_start);
        }
        let stand_ins = self
            .report_each_frame
            .then(|| self.gpu.report().stand_ins.clone());
        let shown = {
            let _span = CpuProfile::span("play_scene");
            self.show_frame(viewer, frame)
        };
        // A run that dies in a later frame still leaves the counts of the frames before it.
        if let Some(before) = stand_ins {
            eprintln!("[gpu] report after frame {frame}");
            self.gpu.report().print(Some(&before));
        }
        let (check, candidate) = shown?;
        self.accepted_base = Some(candidate);
        let captured = self.capture(viewer, frame, check);
        drop(driver);
        if self.update_phase_timers {
            // The take of this frame's snapshot is recorded during `show_frame`, after the update's
            // report; emitting it here, outside the timed spans, also reports a run's last frame.
            self.host.report_graphics_profile()?;
        }
        captured
    }

    pub(crate) fn request_session_capture(
        &mut self,
        viewer: &mut RetainedHost,
        frame: u64,
        path: std::path::PathBuf,
    ) -> Result<bool, PlayError> {
        self.script.request_session_capture(viewer, frame, path)
    }

    /// Exports against the viewer's last accepted frame. Keep the validated disposition until
    /// the scene fetch chooses its mesh views.
    pub(super) fn export_candidate(
        &mut self,
    ) -> Result<(PresentationExport, Option<PrepareProfile>), PlayError> {
        let _span = CpuProfile::span("presentation_export");
        let base = self.accepted_base.as_ref().map(|scene| &scene.base);
        let prepared = {
            let _span = CpuProfile::span("presentation_prepare");
            self.host
                .prepare_presentation_from_base(self.size, FIRST_COVERAGE_TEXTURE, base)?
        };
        let profile = if self.update_phase_timers {
            self.host.presentation_prepare_profile()?
        } else {
            None
        };
        let exported = {
            let _span = CpuProfile::span("presentation_read");
            self.host.read_prepared_presentation(prepared, base)?
        };
        Ok((exported, profile))
    }
}
