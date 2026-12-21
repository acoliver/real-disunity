//! Nonblocking delivery of every completed GPU timestamp frame, in completion order.
use std::collections::VecDeque;
pub use worldrunner_render_post::{FrameTiming, PassEntry, PassId, PassSlot, PassTiming, StageId};

/// Untaken frames the host keeps. The timer completes at most its ring of frames between two
/// presented frames, so a driver that takes once per presented frame never reaches this; a driver
/// that requests timing and never takes loses the oldest frames instead of growing without bound.
pub const MAX_UNTAKEN_GPU_TIMINGS: usize = 64;

/// Whether the host measures GPU passes. A timing request never prevents rendering on an
/// unsupported adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuTiming {
    Disabled,
    /// Requested and offered; completed frames arrive through `take_gpu_timings`.
    Enabled,
    /// Requested, but the device lacks these features. No frame is ever delivered.
    MissingFeatures(wgpu::Features),
}

/// One completed frame's timestamps, identified by the frame id of its statistics and events.
#[derive(Clone, Debug, PartialEq)]
pub enum FrameGpuTiming {
    Complete(FrameTiming),
    /// The backend returned all-zero or reversed counters, with no usable duration.
    InvalidTimestampPair {
        frame_id: u64,
        pass_id: PassId,
    },
}

impl FrameGpuTiming {
    pub fn frame_id(&self) -> u64 {
        match self {
            Self::Complete(frame) => frame.frame_id,
            Self::InvalidTimestampPair { frame_id, .. } => *frame_id,
        }
    }

    fn observed(frame: FrameTiming) -> Self {
        match frame.passes.iter().find(|pass| pass.duration_ns.is_none()) {
            Some(pass) => Self::InvalidTimestampPair {
                frame_id: frame.frame_id,
                pass_id: pass.pass_id,
            },
            None => Self::Complete(frame),
        }
    }
}

/// The host's timing status and the completed frames no driver has taken yet.
#[derive(Debug)]
pub(crate) struct GpuTimings {
    pub(crate) status: GpuTiming,
    untaken: VecDeque<FrameGpuTiming>,
}

impl GpuTimings {
    pub(crate) fn new(requested: bool) -> Self {
        Self {
            status: if requested {
                GpuTiming::Enabled
            } else {
                GpuTiming::Disabled
            },
            untaken: VecDeque::new(),
        }
    }

    /// Appends every frame one timer take returned, in the order it returned them.
    pub(crate) fn deliver(&mut self, frames: Vec<FrameTiming>) {
        for frame in frames {
            if self.untaken.len() == MAX_UNTAKEN_GPU_TIMINGS {
                self.untaken.pop_front();
            }
            self.untaken.push_back(FrameGpuTiming::observed(frame));
        }
    }

    /// The frames since the last take, with the status, for main.
    pub(crate) fn take_return(&mut self) -> Self {
        Self {
            status: self.status,
            untaken: std::mem::take(&mut self.untaken),
        }
    }

    /// Moves the renderer's frames and status into main's copy.
    pub(crate) fn hand_over(&mut self, main: &mut Self) {
        main.status = self.status;
        for frame in self.untaken.drain(..) {
            if main.untaken.len() == MAX_UNTAKEN_GPU_TIMINGS {
                main.untaken.pop_front();
            }
            main.untaken.push_back(frame);
        }
    }

    fn take(&mut self) -> Vec<FrameGpuTiming> {
        self.untaken.drain(..).collect()
    }
}

impl super::RetainedHost {
    pub fn gpu_timing(&self) -> GpuTiming {
        self.gpu_timing.status
    }

    /// Every frame whose timestamps completed since the previous call, oldest first, each with
    /// its frame id. Durations are nanoseconds, scaled by the queue timestamp period. Unusable
    /// counter pairs arrive as `InvalidTimestampPair`, never as fake zeros.
    pub fn take_gpu_timings(&mut self) -> Vec<FrameGpuTiming> {
        self.gpu_timing.take()
    }
}
impl super::RetainedEventHost<'_> {
    pub fn gpu_timing(&self) -> GpuTiming {
        self.host.gpu_timing()
    }

    pub fn take_gpu_timings(&mut self) -> Vec<FrameGpuTiming> {
        self.host.take_gpu_timings()
    }
}
