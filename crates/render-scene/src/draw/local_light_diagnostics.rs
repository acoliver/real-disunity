use std::{
    cell::{Cell, RefCell},
    sync::mpsc,
};
use worldrunner_render_post::{FrameTiming, PassId, PassSlot};

use super::{LocalLightFrameStatistics, SceneGpu};
use crate::renderer::ScenePipelines;

/// One bin for each possible count, including zero and the full authored light capacity.
pub const LOCAL_LIGHT_HISTOGRAM_BINS: usize = worldrunner_render_plan::MAXIMUM_LOCAL_LIGHTS + 1;
pub(crate) const HISTOGRAM_BYTES: u64 = (2 * LOCAL_LIGHT_HISTOGRAM_BINS * 4) as u64;
pub(crate) const HISTOGRAM_BINDING: u32 = 11;
pub(crate) const HISTOGRAM_SHADER_MARKER: &str = "fn record_local_light_counts(";

/// Distribution across fragment shader invocations that evaluated local lighting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalLightHistogram {
    pub bins: [u32; LOCAL_LIGHT_HISTOGRAM_BINS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalLightHistogramSummary {
    pub median: usize,
    pub p95: usize,
    pub max: usize,
}

impl LocalLightHistogram {
    /// Nearest-rank percentiles, including samples in bin zero. No summary for an empty frame.
    pub fn summary(&self) -> Option<LocalLightHistogramSummary> {
        let max = self.bins.iter().rposition(|&n| n != 0)?;
        let total: u64 = self.bins.iter().copied().map(u64::from).sum();
        let percentile = |rank| {
            let mut sum = 0u64;
            self.bins
                .iter()
                .position(|&n| {
                    sum += u64::from(n);
                    sum >= rank
                })
                .expect("percentile rank within histogram")
        };
        Some(LocalLightHistogramSummary {
            median: percentile(total.div_ceil(2)),
            p95: percentile((total * 95).div_ceil(100)),
            max,
        })
    }
}

#[derive(Debug)]
pub struct LocalLightDiagnostics {
    pub frame_id: u64,
    pub cpu: LocalLightFrameStatistics,
    pub candidates: LocalLightHistogram,
    pub survivors: LocalLightHistogram,
    /// Sum of the opaque pass durations, in nanoseconds, if available.
    pub opaque_ns: Option<f64>,
    /// Sum of the transparent alpha pass durations, in nanoseconds, if available.
    pub alpha_ns: Option<f64>,
}

#[derive(Debug, thiserror::Error)]
pub enum LocalLightDiagnosticsError {
    #[error("a local-light capture is already open for this scene")]
    AlreadyCapturing,
    #[error("local-light diagnostics require a writable fragment storage buffer")]
    Unsupported,
    #[error("local-light histogram readback failed: {0}")]
    Map(#[from] wgpu::BufferAsyncError),
    #[error("local-light histogram mapped range is unavailable: {0}")]
    MapRange(#[from] wgpu::MapRangeError),
    #[error("local-light histogram readback was not submitted or the callback was lost")]
    Callback,
    #[error("timestamp frame {actual} does not match local-light frame {expected}")]
    TimingFrame { expected: u64, actual: u64 },
}

#[derive(Debug)]
pub(super) struct Capture {
    frame_id: u64,
    histogram: wgpu::Buffer,
    cpu: Cell<LocalLightFrameStatistics>,
    group: RefCell<Option<(usize, wgpu::BindGroup)>>,
}

/// The histogram copy for one captured frame. It does not keep the scene or encoder borrowed.
#[derive(Debug)]
pub struct PendingLocalLightDiagnostics {
    frame_id: u64,
    cpu: LocalLightFrameStatistics,
    readback: wgpu::Buffer,
    ready: Option<mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>>,
}

impl PendingLocalLightDiagnostics {
    /// Reads the result once, without polling or waiting. Drive the device as usual after
    /// submitting the frame. Supply the matching [`FrameTiming`] from `take_timings` to include
    /// durations, or `None` if timestamp collection is unavailable or not required.
    pub fn try_read(
        &mut self,
        timing: Option<&FrameTiming>,
    ) -> Result<Option<LocalLightDiagnostics>, LocalLightDiagnosticsError> {
        if let Some(timing) = timing.filter(|timing| timing.frame_id != self.frame_id) {
            return Err(LocalLightDiagnosticsError::TimingFrame {
                expected: self.frame_id,
                actual: timing.frame_id,
            });
        }
        let Some(ready) = &self.ready else {
            return Ok(None);
        };
        let result = match ready.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(LocalLightDiagnosticsError::Callback);
            }
        };
        self.ready = None;
        result?;
        let mapped = self.readback.slice(..).get_mapped_range()?;
        let mut words = mapped
            .chunks_exact(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("histogram counter is a u32")));
        let mut histogram = || LocalLightHistogram {
            bins: std::array::from_fn(|_| words.next().expect("fixed-size histogram")),
        };
        let candidates = histogram();
        let survivors = histogram();
        drop(mapped);
        self.readback.unmap();
        Ok(Some(LocalLightDiagnostics {
            frame_id: self.frame_id,
            cpu: self.cpu,
            candidates,
            survivors,
            opaque_ns: timing.and_then(|timing| duration(timing, PassSlot::Opaque)),
            alpha_ns: timing.and_then(|timing| duration(timing, PassSlot::TransparentAlpha)),
        }))
    }
}

fn duration(timing: &FrameTiming, slot: PassSlot) -> Option<f64> {
    let mut values = timing.passes.iter().filter_map(|pass| {
        matches!(pass.pass_id, PassId::Geometry(entry) if entry.slot() == slot)
            .then_some(pass.duration_ns)
    });
    let first = values.next()??;
    values.try_fold(first, |sum, value| value.map(|value| sum + value))
}

impl SceneGpu {
    /// Instruments this scene's next forward frame. Call before preparing its geometry, then
    /// finish the capture on the same encoder before submitting. Use the same `frame_id` for
    /// [`crate::compositor::FrameRenderer::begin_timing`] if collecting timestamps.
    pub fn begin_local_light_diagnostics(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame_id: u64,
    ) -> Result<(), LocalLightDiagnosticsError> {
        if self.light_capture.is_some() {
            return Err(LocalLightDiagnosticsError::AlreadyCapturing);
        }
        if device.limits().max_storage_buffers_per_shader_stage < 2 {
            return Err(LocalLightDiagnosticsError::Unsupported);
        }
        let histogram = buffer(
            device,
            "local-light histogram",
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
        );
        encoder.clear_buffer(&histogram, 0, None);
        self.light_capture = Some(Capture {
            frame_id,
            histogram,
            cpu: Cell::new(self.local_lights.statistics(0)),
            group: RefCell::default(),
        });
        Ok(())
    }

    /// Enqueues a histogram copy and restores stock pipelines for subsequent frames. No copy,
    /// map, or allocation occurs if the scene was not capturing.
    #[must_use]
    pub fn finish_local_light_diagnostics(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Option<PendingLocalLightDiagnostics> {
        let capture = self.light_capture.take()?;
        let readback = buffer(
            device,
            "local-light histogram readback",
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        encoder.copy_buffer_to_buffer(&capture.histogram, 0, &readback, 0, HISTOGRAM_BYTES);
        let (send, ready) = mpsc::channel();
        encoder.map_buffer_on_submit(&readback, wgpu::MapMode::Read, .., move |result| {
            let _ = send.send(result);
        });
        Some(PendingLocalLightDiagnostics {
            frame_id: capture.frame_id,
            cpu: capture.cpu.get(),
            readback,
            ready: Some(ready),
        })
    }

    /// Disarms diagnostics when discarding the frame encoder.
    pub fn cancel_local_light_diagnostics(&mut self) {
        self.light_capture = None;
    }

    pub(super) fn record_light_upload(&self, slot: usize) {
        if let Some(capture) = &self.light_capture {
            capture.cpu.set(self.local_lights.statistics_for_slot(slot));
        }
    }

    pub(super) fn instrument_forward(&self, selected: &ScenePipelines) -> Option<ScenePipelines> {
        self.light_capture
            .as_ref()
            .map(|_| selected.local_light_diagnostics_variant())
    }

    pub(crate) fn prepare_forward_geometry(
        &self,
        pipelines: &ScenePipelines,
        frame: &crate::frame::FrameUniform,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let selected = self.selected_pipelines(pipelines, frame);
        let lit = self.instrument_forward(&selected);
        let pipelines = lit.as_ref().unwrap_or(&selected);
        self.prepare_terrain_selected(pipelines)?;
        self.prepare_object_context(pipelines.object_context())
    }

    pub(in crate::draw) fn forward_frame_group(
        &self,
        pipelines: &ScenePipelines,
    ) -> wgpu::BindGroup {
        let Some(capture) = &self.light_capture else {
            return self.drawing_frame_group();
        };
        let slot = self.drawing_frame_slot();
        let mut group = capture.group.borrow_mut();
        if group.as_ref().is_none_or(|(bound, _)| *bound != slot) {
            *group = Some((
                slot,
                self.decals.histogram_group(
                    pipelines.frame_layout(),
                    slot,
                    &self.frame_slots[slot].0,
                    &capture.histogram,
                ),
            ));
        }
        group.as_ref().expect("diagnostic frame group").1.clone()
    }
}

fn buffer(device: &wgpu::Device, label: &str, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: HISTOGRAM_BYTES,
        usage,
        mapped_at_creation: false,
    })
}
