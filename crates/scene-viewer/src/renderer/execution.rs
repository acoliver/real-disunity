use std::{marker::PhantomData, rc::Rc, sync::Arc};
use winit::window::Window;
use worldrunner_render_gpu::{
    flight::{Admission, AdmissionError, FrameAdmission},
    submission::SubmissionAuthority,
    surface::{AcquiredFrame, Presenter},
};

use super::{GpuContext, ViewerError, surface_error};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SurfaceOutput {
    Drawable,
    DrawableOrOffscreen,
    Offscreen,
}

pub(super) struct ReadyFrame {
    pub admission: Admission,
    pub frame: OutputFrame,
}

pub(super) struct OutputFrame {
    pub texture: wgpu::Texture,
    pub surface: Option<wgpu::SurfaceTexture>,
}

/// Surface and window operations stay on the event-loop thread on every platform.
/// Completion progress uses nonblocking polling; there is no worker to join on shutdown.
pub(super) struct SurfaceExecution {
    pub(super) presenter: Presenter<'static>,
    instance: wgpu::Instance,
    window: Option<Arc<Window>>,
    flight: FrameAdmission,
    /// The lane that presents this surface's drawables; drained before the surface goes.
    authority: SubmissionAuthority,
    recreated: bool,
    offscreen: Option<wgpu::Texture>,
    #[cfg(all(test, target_os = "linux"))]
    pub(super) acquisitions: std::collections::VecDeque<wgpu::CurrentSurfaceTexture>,
    _event_thread: PhantomData<Rc<()>>,
}

impl SurfaceExecution {
    pub fn new(
        presenter: Presenter<'static>,
        instance: wgpu::Instance,
        window: Arc<Window>,
        capacity: usize,
        authority: SubmissionAuthority,
    ) -> Result<Self, ViewerError> {
        Ok(Self {
            presenter,
            instance,
            window: Some(window),
            authority,
            recreated: false,
            offscreen: None,
            flight: FrameAdmission::new(capacity)
                .map_err(|error| ViewerError::Gpu(error.to_string()))?,
            #[cfg(all(test, target_os = "linux"))]
            acquisitions: std::collections::VecDeque::new(),
            _event_thread: PhantomData,
        })
    }

    #[cfg(target_os = "android")]
    pub(super) fn detach_surface(&mut self) {
        // A queued submission may still hold one of this surface's drawables.
        self.drain_lane();
        self.presenter.detach_surface();
        self.window = None;
    }

    #[cfg(target_os = "android")]
    pub(super) fn attach_surface(&mut self, window: Arc<Window>) -> Result<(), ViewerError> {
        let surface = self.instance.create_surface(window.clone())?;
        self.presenter
            .attach_surface(surface)
            .map_err(surface_error)?;
        self.window = Some(window);
        Ok(())
    }

    fn window(&self) -> &Arc<Window> {
        self.window.as_ref().expect("attached surface window")
    }

    /// Pushes the frame to the submission lane, which presents the drawable right after the
    /// frame's submit; acquire and the window notification stay on this thread.
    pub fn submit_prepared(
        &self,
        ready: ReadyFrame,
        prepared: worldrunner_render_gpu::submission::PreparedFrame,
    ) -> Result<worldrunner_render_gpu::flight::CompletionTicket, ViewerError> {
        let present = ready.frame.surface;
        if present.is_some() {
            let _span = crate::cpu_profile::CpuProfile::span("present");
            self.window().pre_present_notify();
        }
        self.flight
            .submit_prepared(ready.admission, prepared, present)
            .map_err(|error| ViewerError::Gpu(error.to_string()))
    }

    /// Waits until the lane has run every queued job, so none still holds a drawable. A lost
    /// device leaves nothing to present, so its error is not a reason to keep the surface.
    fn drain_lane(&self) {
        let _ = self.authority.wait_submitted();
    }

    pub(super) fn capture_flight(&self) -> &FrameAdmission {
        &self.flight
    }

    pub fn take_recreated(&mut self) -> bool {
        std::mem::take(&mut self.recreated)
    }

    pub fn resize(&mut self, device: &wgpu::Device, size: [u32; 2]) -> Result<(), ViewerError> {
        self.presenter.resize(device, size).map_err(surface_error)?;
        Ok(())
    }

    pub fn acquire(
        &mut self,
        context: &GpuContext,
        output: SurfaceOutput,
    ) -> Result<Option<ReadyFrame>, ViewerError> {
        let _span = crate::cpu_profile::CpuProfile::span("surface_acquire");
        let _configuration = if self.presenter.has_pending_transition() {
            match context.submission().try_configuration() {
                Ok(guard) => Some(guard),
                Err(worldrunner_render_gpu::submission::SubmitError::Busy) => return Ok(None),
                Err(error) => return Err(ViewerError::Gpu(error.to_string())),
            }
        } else {
            None
        };
        let flight = self.flight.clone();
        let mut surface = NativeSurface {
            execution: self,
            context,
            output,
        };
        acquire_frame(&mut surface, &flight)
            .map(|ready| ready.map(|(admission, frame)| ReadyFrame { admission, frame }))
    }
}

trait SurfaceOps {
    type Frame;
    fn suspended(&self) -> bool;
    fn pending(&self) -> bool;
    fn apply(&mut self) -> Result<(), ViewerError>;
    fn acquire(&mut self) -> Result<Option<Self::Frame>, ViewerError>;
}

/// This synchronous boundary propagates acquisition failures without a response channel.
fn acquire_frame<S: SurfaceOps>(
    surface: &mut S,
    flight: &FrameAdmission,
) -> Result<Option<(Admission, S::Frame)>, ViewerError> {
    if surface.suspended() {
        return Ok(None);
    }
    if surface.pending() {
        if !flight.is_idle() {
            return Ok(None);
        }
        surface.apply()?;
    }
    let admission = match flight.try_acquire() {
        Ok(admission) => admission,
        Err(AdmissionError::WouldBlock) => return Ok(None),
        Err(error) => return Err(ViewerError::Gpu(error.to_string())),
    };
    let Some(frame) = surface.acquire()? else {
        return Ok(None);
    };
    Ok(Some((admission, frame)))
}

struct NativeSurface<'a> {
    execution: &'a mut SurfaceExecution,
    context: &'a GpuContext,
    output: SurfaceOutput,
}

impl NativeSurface<'_> {
    fn offscreen_frame(&mut self) -> OutputFrame {
        let config = self.execution.presenter.configuration();
        let size = [config.width, config.height];
        let target = &mut self.execution.offscreen;
        if target.as_ref().is_none_or(|texture| {
            [texture.width(), texture.height()] != size || texture.format() != config.format
        }) {
            *target = Some(super::target::texture(
                self.context.device(),
                size,
                config.format,
            ));
        }
        OutputFrame {
            texture: target.as_ref().expect("offscreen output allocated").clone(),
            surface: None,
        }
    }
}
impl SurfaceOps for NativeSurface<'_> {
    type Frame = OutputFrame;
    fn suspended(&self) -> bool {
        self.execution.presenter.is_suspended()
    }
    fn pending(&self) -> bool {
        self.execution.presenter.has_pending_transition()
    }
    fn apply(&mut self) -> Result<(), ViewerError> {
        let execution = &mut *self.execution;
        if matches!(
            execution
                .presenter
                .apply_pending(self.context.device())
                .map_err(surface_error)?,
            AcquiredFrame::Recreate
        ) {
            let surface = execution
                .instance
                .create_surface(execution.window().clone())?;
            let capabilities = surface.get_capabilities(self.context.adapter());
            execution
                .presenter
                .replace_surface(surface, &capabilities, self.context.device())
                .map_err(surface_error)?;
            execution.recreated = true;
        }
        Ok(())
    }
    fn acquire(&mut self) -> Result<Option<Self::Frame>, ViewerError> {
        if self.output == SurfaceOutput::Offscreen {
            return Ok(Some(self.offscreen_frame()));
        }
        let outcome = self.acquire_drawable()?;
        Ok(match outcome {
            AcquiredFrame::Frame(frame) => {
                self.execution.offscreen = None;
                Some(OutputFrame {
                    texture: frame.texture.clone(),
                    surface: Some(frame),
                })
            }
            AcquiredFrame::Occluded if self.output == SurfaceOutput::DrawableOrOffscreen => {
                Some(self.offscreen_frame())
            }
            _ => None,
        })
    }
}

impl NativeSurface<'_> {
    fn acquire_drawable(&mut self) -> Result<AcquiredFrame, ViewerError> {
        #[cfg(all(test, target_os = "linux"))]
        if let Some(outcome) = self.execution.acquisitions.pop_front() {
            return self
                .execution
                .presenter
                .handle_acquired(self.context.device(), outcome)
                .map_err(surface_error);
        }
        self.execution
            .presenter
            .acquire(self.context.device())
            .map_err(surface_error)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod test_hooks;
#[cfg(test)]
mod tests;

impl Drop for SurfaceExecution {
    fn drop(&mut self) {
        self.drain_lane();
    }
}
