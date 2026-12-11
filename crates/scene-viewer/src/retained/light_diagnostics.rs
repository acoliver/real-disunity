//! Opt-in local-light diagnostics for frames the viewer presents.
//!
//! A driver asks for the next `n` presented frames. The viewer opens each capture inside its own
//! frame encode, around the same scene passes the frame draws, and delivers each report under the
//! frame id that [`super::RetainedHost::take_gpu_timings`] uses. Pair the two by frame id for
//! opaque and alpha durations. Without a request nothing is armed and the stock path runs.
use std::collections::VecDeque;
pub use worldrunner_render_scene::draw::{
    LOCAL_LIGHT_HISTOGRAM_BINS, LocalLightDiagnostics, LocalLightDiagnosticsError,
    LocalLightFrameStatistics, LocalLightHistogram, LocalLightHistogramSummary,
};

/// Untaken reports the host keeps; a driver that never takes loses the oldest instead.
pub const MAX_UNTAKEN_LIGHT_DIAGNOSTICS: usize = 64;

/// One requested frame's outcome.
#[derive(Debug)]
pub enum FrameLightDiagnostics {
    Complete(Box<LocalLightDiagnostics>),
    /// The frame was drawn but not measured: the device lacks writable fragment storage, the
    /// submission was discarded, or the readback failed.
    Unavailable {
        frame_id: u64,
        error: LocalLightDiagnosticsError,
    },
}

impl FrameLightDiagnostics {
    pub fn frame_id(&self) -> u64 {
        match self {
            Self::Complete(report) => report.frame_id,
            Self::Unavailable { frame_id, .. } => *frame_id,
        }
    }
}

/// Requested frames not yet armed and finished reports not yet taken.
#[derive(Debug, Default)]
pub(crate) struct LightDiagnosticsState {
    requested: u32,
    untaken: VecDeque<FrameLightDiagnostics>,
}

impl LightDiagnosticsState {
    pub(crate) fn armed(&self) -> bool {
        self.requested > 0
    }

    /// Records that one requested frame opened a capture.
    pub(crate) fn consume(&mut self) {
        self.requested = self.requested.saturating_sub(1);
    }

    pub(crate) fn deliver(&mut self, frame: FrameLightDiagnostics) {
        if self.untaken.len() == MAX_UNTAKEN_LIGHT_DIAGNOSTICS {
            self.untaken.pop_front();
        }
        self.untaken.push_back(frame);
    }
}

impl super::RetainedHost {
    /// Measures local-light shading on the next `frames` presented frames. A later call replaces
    /// the remaining count; zero cancels frames not yet drawn.
    pub fn request_local_light_diagnostics(&mut self, frames: u32) {
        self.light_diagnostics.requested = frames;
    }

    /// Every requested frame whose report finished since the previous call, in completion order.
    pub fn take_local_light_diagnostics(&mut self) -> Vec<FrameLightDiagnostics> {
        self.light_diagnostics.untaken.drain(..).collect()
    }
}

impl super::RetainedEventHost<'_> {
    pub fn request_local_light_diagnostics(&mut self, frames: u32) {
        self.host.request_local_light_diagnostics(frames);
    }

    pub fn take_local_light_diagnostics(&mut self) -> Vec<FrameLightDiagnostics> {
        self.host.take_local_light_diagnostics()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unavailable(frame_id: u64) -> FrameLightDiagnostics {
        FrameLightDiagnostics::Unavailable {
            frame_id,
            error: LocalLightDiagnosticsError::Discarded,
        }
    }

    #[test]
    fn requests_count_down_and_zero_disarms() {
        let mut state = LightDiagnosticsState::default();
        assert!(!state.armed());
        state.requested = 2;
        assert!(state.armed());
        state.consume();
        assert!(state.armed());
        state.consume();
        assert!(!state.armed());
        state.consume();
        assert!(!state.armed());
    }

    #[test]
    fn untaken_reports_keep_order_and_drop_the_oldest_past_the_cap() {
        let mut state = LightDiagnosticsState::default();
        for id in 0..(MAX_UNTAKEN_LIGHT_DIAGNOSTICS as u64 + 3) {
            state.deliver(unavailable(id));
        }
        let ids: Vec<_> = state
            .untaken
            .drain(..)
            .map(|frame| frame.frame_id())
            .collect();
        assert_eq!(ids.len(), MAX_UNTAKEN_LIGHT_DIAGNOSTICS);
        assert_eq!(ids[0], 3);
        assert!(ids.windows(2).all(|pair| pair[1] == pair[0] + 1));
    }
}
