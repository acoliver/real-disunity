use super::{
    FrameOutput, GpuContext, ViewerError,
    execution::{AdmittedFrame, Output, OutputFrame, ReadyFrame, SurfaceExecution, SurfaceOutput},
};
use worldrunner_render_gpu::flight::{Admission, AdmissionError, CompletionTicket, FrameAdmission};
use worldrunner_render_gpu::submission::PreparedFrame;
#[cfg(all(test, target_os = "linux"))]
mod test_hooks;

pub(super) enum Execution {
    Surface(Box<SurfaceExecution>),
    Offscreen {
        texture: wgpu::Texture,
        flight: FrameAdmission,
    },
}
impl Execution {
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(super) fn owns_offscreen_texture(&self, candidate: &wgpu::Texture) -> bool {
        matches!(self, Self::Offscreen { texture, .. } if texture == candidate)
    }

    pub fn offscreen(
        context: &GpuContext,
        size: [u32; 2],
        capacity: usize,
        format: wgpu::TextureFormat,
    ) -> Result<Self, ViewerError> {
        Ok(Self::Offscreen {
            texture: texture(context.device(), size, format),
            flight: FrameAdmission::new(capacity).map_err(|e| ViewerError::Gpu(e.to_string()))?,
        })
    }
    pub fn resize(&mut self, device: &wgpu::Device, size: [u32; 2]) -> Result<(), ViewerError> {
        match self {
            Self::Surface(surface) => surface.resize(device, size),
            Self::Offscreen {
                texture: target, ..
            } => {
                if !size.contains(&0) {
                    *target = texture(device, size, target.format());
                }
                Ok(())
            }
        }
    }
    pub fn acquire(
        &mut self,
        context: &GpuContext,
        output: SurfaceOutput,
    ) -> Result<Option<AdmittedFrame>, ViewerError> {
        match self {
            Self::Surface(surface) => surface.acquire(context, output),
            Self::Offscreen { texture, flight } => {
                let admission = match flight.try_acquire() {
                    Ok(admission) => admission,
                    Err(AdmissionError::WouldBlock) => return Ok(None),
                    Err(error) => return Err(ViewerError::Gpu(error.to_string())),
                };
                Ok(Some(AdmittedFrame {
                    admission,
                    output: Output::Now(OutputFrame {
                        texture: texture.clone(),
                        surface: None,
                    }),
                }))
            }
        }
    }
    /// The surface's next drawable for a frame admitted with [`Output::NextDrawable`], which only
    /// a surface admits.
    pub fn acquire_drawable(&mut self, context: &GpuContext) -> Result<OutputFrame, ViewerError> {
        match self {
            Self::Surface(surface) => surface.acquire_drawable(context),
            Self::Offscreen { .. } => {
                unreachable!("an offscreen execution admits frames with their output texture")
            }
        }
    }
    pub fn submit_prepared(
        &mut self,
        ready: ReadyFrame,
        prepared: PreparedFrame,
    ) -> Result<CompletionTicket, ViewerError> {
        match self {
            Self::Surface(surface) => surface.submit_prepared(ready, prepared),
            Self::Offscreen { flight, .. } => flight
                .submit_prepared(ready.admission, prepared, None)
                .map_err(|e| ViewerError::Gpu(e.to_string())),
        }
    }
    pub fn flight(&self) -> &FrameAdmission {
        match self {
            Self::Surface(surface) => surface.capture_flight(),
            Self::Offscreen { flight, .. } => flight,
        }
    }
    /// A capture's own output target, in `format`: the format the frame chain's output stages are
    /// built for.
    pub fn acquire_capture(
        &self,
        context: &GpuContext,
        size: [u32; 2],
        format: wgpu::TextureFormat,
    ) -> Result<Option<ReadyFrame>, ViewerError> {
        let admission = match self.flight().try_acquire() {
            Ok(admission) => admission,
            Err(AdmissionError::WouldBlock) => return Ok(None),
            Err(error) => return Err(ViewerError::Gpu(error.to_string())),
        };
        Ok(Some(ReadyFrame {
            admission,
            frame: OutputFrame {
                texture: texture(context.device(), size, format),
                surface: None,
            },
        }))
    }
    /// Submits an encoded frame with the output it drew into. A windowed frame that has no
    /// drawable was drawn offscreen.
    pub fn submit_frame(
        &mut self,
        windowed: bool,
        admission: Admission,
        frame: Option<OutputFrame>,
        prepared: PreparedFrame,
    ) -> Result<(CompletionTicket, FrameOutput), ViewerError> {
        let frame = frame.expect("an encoded frame has its output");
        let output = if windowed && frame.surface.is_none() {
            FrameOutput::Offscreen
        } else {
            FrameOutput::Presented
        };
        let ticket = self.submit_prepared(ReadyFrame { admission, frame }, prepared)?;
        Ok((ticket, output))
    }
    pub fn submit_capture(
        &self,
        ready: ReadyFrame,
        prepared: PreparedFrame,
    ) -> Result<CompletionTicket, ViewerError> {
        self.flight()
            .submit_prepared(ready.admission, prepared, None)
            .map_err(|e| ViewerError::Gpu(e.to_string()))
    }
    pub fn take_recreated(&mut self) -> bool {
        match self {
            Self::Surface(surface) => surface.take_recreated(),
            Self::Offscreen { .. } => false,
        }
    }
}
/// What a frame draws its output into.
pub(super) enum FrameTarget<'a> {
    View(&'a wgpu::TextureView),
    /// The surface's next drawable, acquired into the slot once every pass that does not draw
    /// into it is recorded.
    Drawable(&'a mut Option<OutputFrame>),
}
impl<'a> FrameTarget<'a> {
    pub(super) fn new(
        view: Option<&'a wgpu::TextureView>,
        drawable: &'a mut Option<OutputFrame>,
    ) -> Self {
        match view {
            Some(view) => Self::View(view),
            None => Self::Drawable(drawable),
        }
    }
    /// The view the output passes draw into, acquiring the drawable now if that is the target.
    pub(super) fn view<'v>(
        self,
        execution: &mut Execution,
        context: &GpuContext,
        acquired: &'v mut Option<wgpu::TextureView>,
    ) -> Result<(&'v wgpu::TextureView, bool), ViewerError>
    where
        'a: 'v,
    {
        Ok(match self {
            Self::View(view) => (view, false),
            Self::Drawable(slot) => {
                let frame = slot.insert(execution.acquire_drawable(context)?);
                (acquired.insert(frame.view()), frame.surface.is_some())
            }
        })
    }
}

pub(super) fn texture(
    device: &wgpu::Device,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    worldrunner_render_post::color_texture(device, "retained output", size, format)
}
