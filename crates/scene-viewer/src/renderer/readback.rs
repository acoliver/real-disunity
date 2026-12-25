//! Reads one presented frame back from the GPU, tightly packed and top row first.
use super::{ViewerError, Viewport};
use worldrunner_render_gpu::submission::Submitted;
use worldrunner_render_post::{FrameConfig, contracts::AsyncReadback};
use worldrunner_render_scene::{device::GpuContext, offscreen::RgbaImage};

pub(super) const CAPTURE_READBACK_REQUEST_BYTES: u64 = 256 * 1024 * 1024;

pub(super) struct FirstDrawable {
    pub(super) generation: u64,
    pub(super) frame: u64,
    pub(super) submitted: Submitted,
    pub(super) capture: Capture,
    pub(super) mapping_started: bool,
}

pub(super) struct Capture {
    readback: worldrunner_render_post::Readback,
    mapping: Option<AsyncReadback>,
    #[cfg(feature = "test-support")]
    recorded: Option<(
        worldrunner_render_gpu::submission::Publications,
        std::sync::Arc<std::sync::atomic::AtomicU64>,
    )>,
    viewport: Viewport,
    format: wgpu::TextureFormat,
}

impl Capture {
    /// A readback of an output of `shape`, which must allow copies out of it.
    pub(super) fn for_output(
        context: &GpuContext,
        shape: super::execution::OutputShape,
    ) -> Result<Self, ViewerError> {
        let device = context.device();
        if !shape.usage.contains(wgpu::TextureUsages::COPY_SRC)
            || !matches!(
                shape.format,
                wgpu::TextureFormat::Rgba8Unorm
                    | wgpu::TextureFormat::Rgba8UnormSrgb
                    | wgpu::TextureFormat::Bgra8Unorm
                    | wgpu::TextureFormat::Bgra8UnormSrgb
            )
        {
            return Err(ViewerError::UnsupportedScene(
                "surface capture requires copyable RGBA8 or BGRA8 output",
            ));
        }
        let viewport = Viewport {
            width: shape.size[0],
            height: shape.size[1],
        };
        let format = shape.format;
        let config = FrameConfig::new([viewport.width, viewport.height], format, 1);
        config.validate(&device.limits())?;
        Ok(Self {
            readback: worldrunner_render_post::Readback::new(
                device,
                context.submission().census(),
                config,
                CAPTURE_READBACK_REQUEST_BYTES,
            )?,
            mapping: None,
            #[cfg(feature = "test-support")]
            recorded: None,
            viewport,
            format,
        })
    }
    pub(super) fn matches(&self, shape: super::execution::OutputShape) -> bool {
        [self.viewport.width, self.viewport.height] == shape.size && self.format == shape.format
    }
    #[cfg(feature = "test-support")]
    pub(super) fn srgb8_extent(&self) -> Option<[u32; 2]> {
        matches!(
            self.format,
            wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8UnormSrgb
        )
        .then_some([self.viewport.width, self.viewport.height])
    }
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(super) fn readback(&self) -> &worldrunner_render_post::Readback {
        &self.readback
    }
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(super) fn is_mapping(&self) -> bool {
        self.mapping.is_some()
    }
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(super) fn matches_route(&self, viewport: Viewport, format: wgpu::TextureFormat) -> bool {
        self.viewport == viewport && self.format == format
    }
    pub(super) fn begin(&mut self) -> Result<(), ViewerError> {
        self.mapping = Some(self.readback.begin_async()?);
        Ok(())
    }
    pub(super) fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
    ) -> Result<(), ViewerError> {
        self.readback.encode(encoder, source)?;
        #[cfg(feature = "test-support")]
        self.record_composed_copy(encoder);
        Ok(())
    }
    #[cfg(feature = "test-support")]
    fn record_composed_copy(&mut self, encoder: &wgpu::CommandEncoder) {
        use std::sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        };
        use worldrunner_render_gpu::submission::Publications;
        self.recorded = None;
        if crate::entry_observation::observing()
            && let Ok(mut frame) = Publications::for_encoder(encoder)
        {
            let serial = Arc::new(AtomicU64::new(0));
            let (authority, stamp) = (frame.authority().clone(), serial.clone());
            frame.stage(move || stamp.store(authority.submitted_serial(), Ordering::Release));
            self.recorded = Some((frame, serial));
        }
    }
    #[cfg(feature = "test-support")]
    pub(super) fn observe_delivery(
        &self,
        ticket: &worldrunner_render_gpu::flight::CompletionTicket,
    ) {
        if let Some((frame, serial)) = &self.recorded {
            crate::entry_observation::composed_capture(crate::entry_observation::ComposedCapture {
                frame: frame.clone(),
                serial: serial.load(std::sync::atomic::Ordering::Acquire),
                ticket: ticket.clone(),
            });
        }
    }
    pub(super) fn try_read(&mut self) -> Result<Option<RgbaImage>, ViewerError> {
        let mapping = self
            .mapping
            .as_mut()
            .ok_or_else(|| ViewerError::Driver("submitted readback mapping is missing".into()))?;
        let Some(mut pixels) = self.readback.try_read_async(mapping)? else {
            return Ok(None);
        };
        self.mapping = None;
        if matches!(
            self.format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        ) {
            for pixel in pixels.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
        }
        Ok(Some(RgbaImage {
            viewport: self.viewport,
            pixels,
        }))
    }
}
