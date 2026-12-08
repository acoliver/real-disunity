use super::{CpuProfile, PlayError, PlayerRetainedDriver, RetainedHost, RetainedTick};
use crate::window_script::Turn;

impl PlayerRetainedDriver {
    /// Advances the game one frame and brings the viewer's scene to the frame it shows, unless a
    /// capture is outstanding, which holds the game, the lights, the UI and the camera as they
    /// were so the capture shows the frame that asked for it.
    pub(super) fn step(
        &mut self,
        viewer: &mut RetainedHost,
        tick: &RetainedTick,
    ) -> Result<(), PlayError> {
        let turn = self.script.next(tick);
        let Turn::Advance { frame, .. } = turn else {
            return self.check_waiting();
        };
        CpuProfile::start_update(frame);
        let _driver = CpuProfile::span("driver_step");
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
            self.script.advance(&mut self.host, &turn)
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
        let check = shown?;
        self.capture(viewer, frame, check)
    }
}
