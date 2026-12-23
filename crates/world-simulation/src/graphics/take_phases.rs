//! Where a graphics snapshot take spends its time, recorded only while measurements are on.
//!
//! The phases are disjoint spans of [`GraphicsSnapshot::take`](super::GraphicsSnapshot::take), so
//! their sum never exceeds [`TakePhase::Total`]. The rest of the total is glue between spans and,
//! in a build that verifies the retained snapshot against a fresh one, that verification.
//! [`TakePhase::UiMaterials`] belongs to `take_with_materials` and lies outside the total.

use std::time::Instant;

use super::{GraphicsMeasurements, GraphicsState};

/// One span of a snapshot take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakePhase {
    /// The whole of `GraphicsSnapshot::take`.
    Total,
    /// Draining the frame's work, retired textures and captured sets from the world.
    Drain,
    /// Moving the frame's work and record sets into the snapshot.
    Attach,
    /// Updating the retained render texture table.
    Textures,
    /// Reading the presentation changes since the last take.
    Changes,
    /// Checking and rebuilding the camera section.
    Cameras,
    /// Checking and rebuilding the light section.
    Lights,
    /// Deciding whether the retained renderer table can be refreshed in place.
    RendererScan,
    /// Re-reading the renderer entries whose placement changed.
    RendererRefresh,
    /// Rebuilding the whole renderer table.
    RendererRebuild,
    /// Keying and refreshing the selected materials and their shaders.
    Materials,
    /// Keying and reading the buffers the selected materials bind.
    Buffers,
    /// Keying and reading the compute shaders and buffers of the frame's dispatches.
    Compute,
    /// Updating the global shader state and the environment.
    GlobalEnvironment,
    /// Copying the renderer table into the snapshot.
    CopyRenderers,
    /// Copying the resource sections (materials, shaders, compute) into the snapshot.
    CopyResources,
    /// Adding the materials of the UI draws, outside the total.
    UiMaterials,
}

impl TakePhase {
    pub const COUNT: usize = 17;

    /// Every phase, in the order it is reported.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Total,
        Self::Drain,
        Self::Attach,
        Self::Textures,
        Self::Changes,
        Self::Cameras,
        Self::Lights,
        Self::RendererScan,
        Self::RendererRefresh,
        Self::RendererRebuild,
        Self::Materials,
        Self::Buffers,
        Self::Compute,
        Self::GlobalEnvironment,
        Self::CopyRenderers,
        Self::CopyResources,
        Self::UiMaterials,
    ];

    /// The name a report prints for the phase.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Total => "total",
            Self::Drain => "drain",
            Self::Attach => "attach",
            Self::Textures => "textures",
            Self::Changes => "changes",
            Self::Cameras => "cameras",
            Self::Lights => "lights",
            Self::RendererScan => "renderer_scan",
            Self::RendererRefresh => "renderer_refresh",
            Self::RendererRebuild => "renderer_rebuild",
            Self::Materials => "materials",
            Self::Buffers => "buffers",
            Self::Compute => "compute",
            Self::GlobalEnvironment => "global_environment",
            Self::CopyRenderers => "copy_renderers",
            Self::CopyResources => "copy_resources",
            Self::UiMaterials => "ui_materials",
        }
    }
}

impl GraphicsMeasurements {
    /// Nanoseconds spent in `phase` since the preceding snapshot.
    #[must_use]
    pub fn phase_ns(&self, phase: TakePhase) -> u64 {
        self.phase_ns[phase as usize]
    }

    /// Every phase with its nanoseconds, in report order; a phase that did not run has zero.
    pub fn phases(&self) -> impl Iterator<Item = (TakePhase, u64)> + '_ {
        TakePhase::ALL
            .into_iter()
            .map(|phase| (phase, self.phase_ns(phase)))
    }
}

impl GraphicsState {
    /// The start of a span, or `None` when measurements are off so no clock is read.
    pub(super) fn phase_start(&self) -> Option<Instant> {
        self.graphics_measurements.as_ref().map(|_| Instant::now())
    }

    /// Adds the time since `started` to `phase`.
    pub(super) fn phase_end(&mut self, phase: TakePhase, started: Option<Instant>) {
        if let (Some(metrics), Some(started)) = (self.graphics_measurements.as_mut(), started) {
            let ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
            let slot = &mut metrics.phase_ns[phase as usize];
            *slot = slot.saturating_add(ns);
        }
    }

    /// Whether measurements are on, for counts that cost a walk to compute.
    pub(super) fn measuring(&self) -> bool {
        self.graphics_measurements.is_some()
    }

    /// Adds bytes of buffer contents copied because something still read them when they were written.
    pub(super) fn count_buffer_bytes(&mut self, bytes: u64) {
        if let Some(metrics) = self.graphics_measurements.as_mut() {
            metrics.cbuf_bytes_cloned = metrics.cbuf_bytes_cloned.saturating_add(bytes);
        }
    }

    /// Notes why a take rebuilt the renderer table instead of refreshing it.
    pub(super) fn note_renderer_rebuild(&mut self, reason: &'static str) {
        if let Some(metrics) = self.graphics_measurements.as_mut() {
            metrics.renderer_rebuild_reasons.push(reason);
        }
    }

    /// Adds bytes of the renderer table a take copied because another snapshot still held it.
    pub(super) fn count_renderer_cow_bytes(&mut self, bytes: u64) {
        if let Some(metrics) = self.graphics_measurements.as_mut() {
            metrics.renderer_vec_cow_bytes = metrics.renderer_vec_cow_bytes.saturating_add(bytes);
        }
    }
}
