//! Opt-in local-light diagnostics for the viewer's own frames.
//!
//! A driver asks for the next `n` admitted frames, presented or drawn offscreen. Each one yields
//! exactly one [`FrameLightDiagnostics`] under the frame id that
//! [`super::RetainedHost::take_gpu_timings`] uses. The viewer opens the capture inside its own
//! frame encode, around the stock scene passes. Reports carry no pass durations
//! (`opaque_ns` and `alpha_ns` are `None`); pair them with `take_gpu_timings` by frame id. Capture
//! recipe samples are not measured and spend nothing. Without a request nothing is armed.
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
    /// The capture could not run or be read: the device lacks writable fragment storage, the
    /// submission was discarded, or the readback failed.
    Unavailable {
        frame_id: u64,
        error: LocalLightDiagnosticsError,
    },
    /// The frame did not encode the stock scene passes the capture measures.
    Unmeasured {
        frame_id: u64,
        reason: UnmeasuredFrame,
    },
}

/// Why a requested frame had no stock scene passes to measure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnmeasuredFrame {
    /// The scene uses depth fitting, so the stock scene is drawn by the fitted shadow path.
    DepthFitted,
    /// A game screen replaced the stock scene for this frame.
    GameScreen,
}

impl FrameLightDiagnostics {
    pub fn frame_id(&self) -> u64 {
        match self {
            Self::Complete(report) => report.frame_id,
            Self::Unavailable { frame_id, .. } | Self::Unmeasured { frame_id, .. } => *frame_id,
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
    /// Moves the renderer's outcomes into main's copy and takes its remaining count, unless main
    /// has a newer request the next frame will hand over.
    pub(crate) fn hand_over(&mut self, main: &mut Self, request_pending: bool) {
        if !request_pending {
            main.requested = self.requested;
        }
        for frame in self.untaken.drain(..) {
            main.deliver(frame);
        }
    }

    /// The outcomes since the last take, with the remaining count, for main.
    pub(crate) fn take_return(&mut self) -> Self {
        Self {
            requested: self.requested,
            untaken: std::mem::take(&mut self.untaken),
        }
    }

    pub(crate) fn has_request(&self) -> bool {
        self.requested > 0
    }

    pub(crate) fn request(&mut self, frames: u32) {
        self.requested = frames;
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
    /// Measures local-light shading on the next `frames` admitted frames. Each spends one request
    /// and yields one outcome, measured or not. A later call replaces the remaining count; zero
    /// cancels frames not yet drawn.
    pub fn request_local_light_diagnostics(&mut self, frames: u32) {
        self.light_diagnostics.requested = frames;
        self.changed_inputs.light_diagnostics = Some(frames);
    }

    /// Requested frames not yet drawn.
    pub fn pending_local_light_diagnostics(&self) -> u32 {
        self.light_diagnostics.requested
    }

    /// Every outcome that became ready since the previous call. Outcomes that need no readback
    /// can precede earlier frames' reports, so order by `frame_id` when it matters.
    pub fn take_local_light_diagnostics(&mut self) -> Vec<FrameLightDiagnostics> {
        self.light_diagnostics.untaken.drain(..).collect()
    }
}

impl super::RetainedEventHost<'_> {
    pub fn request_local_light_diagnostics(&mut self, frames: u32) {
        self.host.request_local_light_diagnostics(frames);
    }

    pub fn pending_local_light_diagnostics(&self) -> u32 {
        self.host.pending_local_light_diagnostics()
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
        assert!(!state.has_request());
        state.requested = 2;
        assert!(state.has_request());
        state.consume();
        assert!(state.has_request());
        state.consume();
        assert!(!state.has_request());
        state.consume();
        assert!(!state.has_request());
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
