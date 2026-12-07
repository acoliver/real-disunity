use super::{PlayError, PlayerRetainedDriver, RetainedHost, RetainedTick};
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
        self.resize_screen(viewer.size());
        self.host.set_screen(self.size[0], self.size[1])?;
        if let Some(start) = self.viewer_started.take() {
            crate::startup::report("viewer_startup", start.elapsed());
            crate::startup::before_update(&self.gpu, self.launch_start);
        }
        let profile = self
            .update_phase_timers
            .then(|| worldrunner_scene_viewer::cpu_profile::CpuProfile::frame_profile(frame))
            .flatten();
        if self.update_phase_timers {
            self.host.profile_graphics_update(frame)?;
        }
        let started = self.update_phase_timers.then(std::time::Instant::now);
        let advanced = self.script.advance(&mut self.host, &turn);
        let advance_time = started.map(|start| start.elapsed());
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
        let shown = self.show_frame(viewer, frame);
        // A run that dies in a later frame still leaves the counts of the frames before it.
        if let Some(before) = stand_ins {
            eprintln!("[gpu] report after frame {frame}");
            self.gpu.report().print(Some(&before));
        }
        let check = shown?;
        let result = self.capture(viewer, frame, check);
        if let Some((started, advance)) = started.zip(advance_time) {
            crate::update_timing::report(frame, started.elapsed(), advance, profile);
        }
        result
    }
}
