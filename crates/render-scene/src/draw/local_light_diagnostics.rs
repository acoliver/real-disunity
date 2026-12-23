#[cfg(test)]
use std::cell::Cell;
use std::sync::{Arc, mpsc};
use worldrunner_render_gpu::census::{CensusEntry, ResourceClass};
use worldrunner_render_gpu::submission::{Publications, TransactionError, TransactionStatus};
use worldrunner_render_post::{FrameTiming, PassId, PassSlot};

use super::{LocalLightFrameStatistics, SceneGpu};
use crate::renderer::ScenePipelines;

/// One bin for each possible count, including zero and the full authored light capacity.
pub const LOCAL_LIGHT_HISTOGRAM_BINS: usize = worldrunner_render_plan::MAXIMUM_LOCAL_LIGHTS + 1;
pub(crate) const HISTOGRAM_BYTES: u64 = (4 * LOCAL_LIGHT_HISTOGRAM_BINS * 4) as u64;
pub(crate) const HISTOGRAM_BINDING: u32 = 11;
pub(crate) const HISTOGRAM_SHADER_MARKER: &str = "fn record_local_light_counts(";

/// Distribution across fragment shader invocations that evaluated local lighting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalLightHistogram {
    pub bins: [u32; LOCAL_LIGHT_HISTOGRAM_BINS],
    /// At least one invocation could not be counted because its bin already held `u32::MAX`.
    pub saturated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalLightHistogramSummary {
    pub median: usize,
    pub p95: usize,
    pub max: usize,
}

impl LocalLightHistogram {
    /// Nearest-rank percentiles, including bin zero. No summary for an empty or saturated histogram.
    pub fn summary(&self) -> Option<LocalLightHistogramSummary> {
        if self.saturated {
            return None;
        }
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
    #[error("local-light diagnostics require a writable fragment storage and binding index 11")]
    Unsupported,
    #[error(transparent)]
    Transaction(#[from] TransactionError),
    #[error("local-light capture does not belong to this scene and recording transaction")]
    ForeignCapture,
    #[error("the local-light capture submission was discarded")]
    Discarded,
    #[error("local-light histogram readback failed: {0}")]
    Map(#[from] wgpu::BufferAsyncError),
    #[error("local-light histogram mapped range is unavailable: {0}")]
    MapRange(#[from] wgpu::MapRangeError),
    #[error("local-light histogram readback callback was lost")]
    Callback,
    #[error("timestamp frame {actual} does not match local-light frame {expected}")]
    TimingFrame { expected: u64, actual: u64 },
}

/// Owns an open capture. Dropping the token disarms it without touching the scene or encoder.
#[derive(Debug)]
#[must_use]
pub struct LocalLightCapture(Option<Arc<Capture>>);

#[derive(Debug)]
pub(super) struct Capture {
    owner: Publications,
    frame_id: u64,
    histogram: wgpu::Buffer,
    cpu: crossbeam_utils::atomic::AtomicCell<LocalLightFrameStatistics>,
    group: parking_lot::RwLock<Option<DiagnosticBinding>>,
    _counted: CensusEntry,
}

#[derive(Debug)]
struct DiagnosticBinding {
    stock: wgpu::BindGroup,
    layout: wgpu::BindGroupLayout,
    group: wgpu::BindGroup,
}

/// The histogram copy for one captured frame. It does not keep the scene or encoder borrowed.
#[derive(Debug)]
pub struct PendingLocalLightDiagnostics {
    owner: Publications,
    frame_id: u64,
    cpu: LocalLightFrameStatistics,
    readback: wgpu::Buffer,
    ready: Option<mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>>,
    _counted: CensusEntry,
}

impl PendingLocalLightDiagnostics {
    /// Reads the result once, without polling or waiting. Drive the device as usual after
    /// submitting the frame. Supply the matching [`FrameTiming`] from `take_timings` to include
    /// durations, or `None` if timestamp collection is unavailable or not required.
    /// A discarded transaction returns [`LocalLightDiagnosticsError::Discarded`] once,
    /// then `Ok(None)` on subsequent calls.
    pub fn try_read(
        &mut self,
        timing: Option<&FrameTiming>,
    ) -> Result<Option<LocalLightDiagnostics>, LocalLightDiagnosticsError> {
        let Some(ready) = &self.ready else {
            return Ok(None);
        };
        if self.owner.status() == TransactionStatus::Cancelled {
            self.ready = None;
            return Err(LocalLightDiagnosticsError::Discarded);
        }
        if let Some(timing) = timing.filter(|timing| timing.frame_id != self.frame_id) {
            return Err(LocalLightDiagnosticsError::TimingFrame {
                expected: self.frame_id,
                actual: timing.frame_id,
            });
        }
        let result = match ready.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.ready = None;
                return Err(LocalLightDiagnosticsError::Callback);
            }
        };
        self.ready = None;
        result?;
        let mapped = self.readback.slice(..).get_mapped_range()?;
        let mut words = mapped
            .chunks_exact(4)
            .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("histogram counter is a u32")));
        let candidates = read_histogram(&mut words);
        let survivors = read_histogram(&mut words);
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

fn read_histogram(words: &mut impl Iterator<Item = u32>) -> LocalLightHistogram {
    let mut bins = std::array::from_fn(|_| words.next().expect("fixed-size histogram"));
    let mut saturated = false;
    for bin in &mut bins {
        if words.next().expect("fixed-size overflow flags") != 0 {
            *bin = u32::MAX;
            saturated = true;
        }
    }
    LocalLightHistogram { bins, saturated }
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
    /// Instruments this scene in the supplied recording transaction. Call before geometry
    /// preparation, passing the adapter that created `device`. Use the same `frame_id` for
    /// [`crate::compositor::FrameRenderer::begin_timing`] if collecting timestamps.
    pub fn begin_local_light_diagnostics(
        &mut self,
        device: &wgpu::Device,
        adapter: &wgpu::Adapter,
        encoder: &mut wgpu::CommandEncoder,
        frame_id: u64,
    ) -> Result<LocalLightCapture, LocalLightDiagnosticsError> {
        if !crate::renderer::local_light_diagnostics::supported(device, adapter) {
            return Err(LocalLightDiagnosticsError::Unsupported);
        }
        let owner = Publications::for_encoder(encoder)?;
        if self.active_light_capture().is_some() {
            return Err(LocalLightDiagnosticsError::AlreadyCapturing);
        }
        let (histogram, counted) = buffer(
            device,
            owner.authority().census(),
            "local-light histogram",
            ResourceClass::Staging,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
        );
        encoder.clear_buffer(&histogram, 0, None);
        let capture = Arc::new(Capture {
            owner,
            frame_id,
            histogram,
            cpu: crossbeam_utils::atomic::AtomicCell::default(),
            group: parking_lot::RwLock::default(),
            _counted: counted,
        });
        self.light_capture = Arc::downgrade(&capture);
        Ok(LocalLightCapture(Some(capture)))
    }

    /// Enqueues the histogram copy on the originating encoder and consumes the open capture.
    /// A mismatched token or encoder leaves the capture unchanged.
    pub fn finish_local_light_diagnostics(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        token: &mut LocalLightCapture,
    ) -> Result<PendingLocalLightDiagnostics, LocalLightDiagnosticsError> {
        let capture = self.take_light_capture(encoder, token)?;
        let (readback, counted) = buffer(
            device,
            capture.owner.authority().census(),
            "local-light histogram readback",
            ResourceClass::Staging,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        encoder.copy_buffer_to_buffer(&capture.histogram, 0, &readback, 0, HISTOGRAM_BYTES);
        let (send, ready) = mpsc::channel();
        encoder.map_buffer_on_submit(&readback, wgpu::MapMode::Read, .., move |result| {
            let _ = send.send(result);
        });
        Ok(PendingLocalLightDiagnostics {
            owner: capture.owner.clone(),
            frame_id: capture.frame_id,
            cpu: capture.cpu.load(),
            readback,
            ready: Some(ready),
            _counted: counted,
        })
    }

    /// Disarms the open capture without enqueuing a readback.
    pub fn cancel_local_light_diagnostics(
        &mut self,
        encoder: &wgpu::CommandEncoder,
        token: &mut LocalLightCapture,
    ) -> Result<(), LocalLightDiagnosticsError> {
        self.take_light_capture(encoder, token).map(drop)
    }

    fn take_light_capture(
        &mut self,
        encoder: &wgpu::CommandEncoder,
        token: &mut LocalLightCapture,
    ) -> Result<Arc<Capture>, LocalLightDiagnosticsError> {
        let owner = Publications::for_encoder(encoder)?;
        if !token.0.as_ref().is_some_and(|capture| {
            std::ptr::eq(self.light_capture.as_ptr(), Arc::as_ptr(capture))
                && capture.owner.same_transaction(&owner)
        }) {
            return Err(LocalLightDiagnosticsError::ForeignCapture);
        }
        self.light_capture = std::sync::Weak::new();
        Ok(token.0.take().expect("validated capture token"))
    }

    fn active_light_capture(&self) -> Option<Arc<Capture>> {
        self.light_capture.upgrade().filter(|capture| {
            Publications::current().is_some_and(|owner| owner.same_transaction(&capture.owner))
        })
    }

    pub(super) fn record_light_upload(&self, slot: usize) {
        if let Some(capture) = self.active_light_capture() {
            let stats = self.local_lights.statistics_for_slot(slot);
            capture.cpu.store(stats);
        }
    }

    pub(super) fn instrument_forward(&self, selected: &ScenePipelines) -> Option<ScenePipelines> {
        self.active_light_capture()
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

    /// The committed frame's local-light statistics, for a forward draw outside the transaction
    /// that committed the frame while a capture is open. The draw returns them, and the recording
    /// thread stores them with [`Self::record_drawn_light_statistics`].
    pub(in crate::draw) fn forward_light_statistics(&self) -> Option<LocalLightFrameStatistics> {
        self.active_light_capture()?;
        (!self.drawing_in_transaction()).then(|| {
            self.local_lights
                .committed_statistics(self.drawing_frame_slot())
        })
    }

    /// Stores statistics a forward draw returned into the open capture of this transaction.
    pub(crate) fn record_drawn_light_statistics(&self, stats: LocalLightFrameStatistics) {
        if let Some(capture) = self.active_light_capture() {
            capture.cpu.store(stats);
        }
    }

    pub(in crate::draw) fn forward_frame_group(
        &self,
        pipelines: &ScenePipelines,
    ) -> wgpu::BindGroup {
        let Some(capture) = self.active_light_capture() else {
            return self.drawing_frame_group();
        };
        let stock = self.drawing_frame_binding();
        let layout = pipelines.frame_layout();
        let mut binding = capture.group.write();
        if binding
            .as_ref()
            .is_none_or(|bound| bound.stock != stock.group || bound.layout != *layout)
        {
            #[cfg(test)]
            COUNTS.with(|counts| {
                let [buffers, groups] = counts.get();
                counts.set([buffers, groups + 1]);
            });
            let group = self.decals.frame_group(
                layout,
                &stock,
                &self.frame_slots[stock.slot].0,
                Some(&capture.histogram),
            );
            *binding = Some(DiagnosticBinding {
                stock: stock.group,
                layout: layout.clone(),
                group,
            });
        }
        binding
            .as_ref()
            .expect("diagnostic frame group")
            .group
            .clone()
    }
}

fn buffer(
    device: &wgpu::Device,
    census: &worldrunner_render_gpu::census::MemoryCensus,
    label: &str,
    class: ResourceClass,
    usage: wgpu::BufferUsages,
) -> (wgpu::Buffer, CensusEntry) {
    #[cfg(test)]
    COUNTS.with(|counts| {
        let [buffers, groups] = counts.get();
        counts.set([buffers + 1, groups]);
    });
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: HISTOGRAM_BYTES,
        usage,
        mapped_at_creation: false,
    });
    let entry = census.track_owned(class, label, buffer.size());
    (buffer, entry)
}

#[cfg(test)]
thread_local! {
    static COUNTS: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
}

#[cfg(test)]
pub(super) fn resource_counts() -> [usize; 2] {
    COUNTS.with(Cell::get)
}

#[cfg(test)]
impl LocalLightCapture {
    pub(super) fn seed_bin(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        value: u32,
    ) {
        let capture = self.0.as_ref().expect("open capture");
        let (src, offset) = capture.owner.stage_upload(device, &value.to_le_bytes());
        encoder.copy_buffer_to_buffer(&src, offset, &capture.histogram, 0, 4);
    }
}
