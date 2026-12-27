use std::{marker::PhantomData, rc::Rc};
use worldrunner_render_gpu::{
    flight::{Admission, AdmissionError, FrameAdmission},
    submission::{SubmissionAuthority, Submitted},
    surface::{AcquiredFrame, Presenter},
};

use super::{GpuContext, ViewerError, surface_error};

/// Where an admitted frame draws: into the surface's next drawable, or offscreen while the
/// window is occluded and the host keeps drawing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SurfaceOutput {
    Drawable,
    Offscreen,
}

pub(super) struct ReadyFrame {
    pub admission: Admission,
    pub frame: OutputFrame,
}

/// The texture a frame draws its output into. A windowed frame draws into its slot of the
/// surface's output ring; the drawable is acquired only at submit, which copies the ring
/// texture into it, so encoding never touches the surface.
pub(super) struct OutputFrame {
    pub texture: worldrunner_render_gpu::census::Tracked<wgpu::Texture>,
    pub lease: worldrunner_render_gpu::submission::FrameLease,
    pub owner: Option<super::target::OutputTexture>,
    /// Whether submit should present this output in the surface's next drawable.
    pub presents: bool,
}

impl OutputFrame {
    pub(super) fn detach_owner(&mut self) {
        if let Some(owner) = self.owner.take() {
            owner.detach();
        }
    }
}

/// An admitted frame and what it will draw its output into.
pub(super) struct AdmittedFrame {
    pub admission: Admission,
    pub output: OutputFrame,
}

impl OutputFrame {
    /// The output's shape and the output.
    pub(super) fn into_parts(self) -> (OutputShape, Self) {
        (OutputShape::of(&self.texture), self)
    }
    pub(super) fn view(&self) -> wgpu::TextureView {
        self.texture
            .create_view(&wgpu::TextureViewDescriptor::default())
    }
}

/// The extent, format and usages of a frame's output, known before its texture exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OutputShape {
    pub size: [u32; 2],
    pub format: wgpu::TextureFormat,
    pub usage: wgpu::TextureUsages,
}
impl OutputShape {
    pub(super) fn of(texture: &wgpu::Texture) -> Self {
        Self {
            size: [texture.width(), texture.height()],
            format: texture.format(),
            usage: texture.usage(),
        }
    }
}

/// The render thread configures and presents the surface. It holds no window: a window's calls
/// are valid only on the event loop, so when the surface is lost the renderer waits for main to
/// make a replacement and hand it over. Completion progress uses nonblocking polling; there is no
/// worker to join on shutdown.
pub(super) struct SurfaceExecution {
    pub(super) presenter: Presenter<'static>,
    flight: FrameAdmission,
    /// The lane that presents this surface's drawables; drained before the surface goes.
    pub(super) authority: SubmissionAuthority,
    /// The last submission that carries a drawable. The next drawable is acquired, and the
    /// surface configured, only once the lane has presented it.
    presenting: Option<Submitted>,
    /// Set once the surface is lost, until main hands over a replacement.
    replacement_needed: bool,
    offscreen: Option<super::target::OutputTexture>,
    /// Each admission slot's output texture for frames that present.
    ring: Vec<Option<super::target::OutputTexture>>,
    /// The copy into a drawable that cannot be a copy destination.
    blit: Option<super::drawable_blit::DrawableBlit>,
    #[cfg(all(test, target_os = "linux"))]
    pub(super) acquisitions: std::collections::VecDeque<wgpu::CurrentSurfaceTexture>,
    _event_thread: PhantomData<Rc<()>>,
}

impl SurfaceExecution {
    pub fn new(
        presenter: Presenter<'static>,
        capacity: usize,
        authority: SubmissionAuthority,
    ) -> Result<Self, ViewerError> {
        Ok(Self {
            presenter,
            authority,
            presenting: None,
            replacement_needed: false,
            offscreen: None,
            ring: Vec::new(),
            blit: None,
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
        self.replacement_needed = false;
    }

    #[cfg(target_os = "android")]
    pub(super) fn attach_surface(
        &mut self,
        surface: wgpu::Surface<'static>,
    ) -> Result<(), ViewerError> {
        self.presenter
            .attach_surface(surface)
            .map_err(surface_error)?;
        self.replacement_needed = false;
        Ok(())
    }

    /// Whether the surface was lost and waits for main to hand over a replacement.
    pub(super) fn replacement_needed(&self) -> bool {
        self.replacement_needed
    }

    /// Binds the replacement main made for a lost surface. A surface that was not waited for is
    /// dropped and reports `false`.
    pub(super) fn replace_surface(
        &mut self,
        surface: wgpu::Surface<'static>,
        context: &GpuContext,
    ) -> Result<bool, ViewerError> {
        if !self.replacement_needed {
            return Ok(false);
        }
        // Configuration needs the surface's drawables back, and the last one may still wait on the
        // lane for its present.
        self.wait_presented()?;
        let capabilities = surface.get_capabilities(context.adapter());
        self.presenter
            .replace_surface(surface, &capabilities, context.device())
            .map_err(surface_error)?;
        self.replacement_needed = false;
        Ok(true)
    }

    /// Pushes the frame to the submission lane. A presenting frame acquires the surface's next
    /// drawable here and copies its output into it in the frame's own submission; the lane
    /// presents it right after. A surface with no drawable to give (occluded, outdated, lost,
    /// timed out or resized since admission) leaves the frame drawn offscreen. Returns whether
    /// the frame presents.
    pub fn submit_prepared(
        &mut self,
        ready: ReadyFrame,
        mut prepared: worldrunner_render_gpu::submission::PreparedFrame,
        context: &GpuContext,
    ) -> Result<(worldrunner_render_gpu::flight::CompletionTicket, bool), ViewerError> {
        let present = if ready.frame.presents {
            self.drawable_for(&ready.frame.texture, &mut prepared, context)?
        } else {
            None
        };
        let presents = present.is_some();
        let ticket = self
            .flight
            .submit_prepared(ready.admission, prepared, present)
            .map_err(|error| ViewerError::Gpu(error.to_string()))?;
        if presents {
            self.presenting = Some(ticket.submitted().clone());
        }
        Ok((ticket, presents))
    }

    /// The next drawable with `output` copied into it by commands recorded after the frame, or
    /// `None` when the surface has none of the output's shape to give.
    fn drawable_for(
        &mut self,
        output: &wgpu::Texture,
        prepared: &mut worldrunner_render_gpu::submission::PreparedFrame,
        context: &GpuContext,
    ) -> Result<Option<wgpu::SurfaceTexture>, ViewerError> {
        let _span = crate::cpu_profile::CpuProfile::span("surface_acquire");
        self.wait_presented()?;
        let mut surface = NativeSurface {
            execution: self,
            context,
            output: SurfaceOutput::Drawable,
        };
        let outcome = surface.acquire_drawable()?;
        let AcquiredFrame::Frame(drawable) = outcome else {
            if matches!(outcome, AcquiredFrame::Recreate) {
                self.replacement_needed = true;
            }
            return Ok(None);
        };
        let target = &drawable.texture;
        if [target.width(), target.height()] != [output.width(), output.height()]
            || target.format() != output.format()
        {
            return Ok(None);
        }
        if target.usage().contains(wgpu::TextureUsages::COPY_DST) {
            prepared.record_after(|encoder| {
                encoder.copy_texture_to_texture(
                    output.as_image_copy(),
                    target.as_image_copy(),
                    output.size(),
                );
            });
        } else {
            let blit = self
                .blit
                .get_or_insert_with(|| super::drawable_blit::DrawableBlit::new(context.device()));
            blit.record(context.device(), prepared, output, target);
        }
        Ok(Some(drawable))
    }

    /// Waits until the lane has presented the last drawable it was given, the only wait for the
    /// lane on this thread in a steady frame.
    fn wait_presented(&mut self) -> Result<(), ViewerError> {
        let Some(previous) = self.presenting.take() else {
            return Ok(());
        };
        previous
            .index()
            .map(drop)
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

    pub fn resize(&mut self, device: &wgpu::Device, size: [u32; 2]) -> Result<(), ViewerError> {
        self.presenter.resize(device, size).map_err(surface_error)?;
        Ok(())
    }

    /// Admits a frame and decides its output; a drawable output is acquired later, by
    /// [`Self::acquire_drawable`].
    pub fn acquire(
        &mut self,
        context: &GpuContext,
        output: SurfaceOutput,
    ) -> Result<Option<AdmittedFrame>, ViewerError> {
        let _configuration = if self.presenter.has_pending_transition() {
            match context.submission().try_configuration() {
                Ok(guard) => Some(guard),
                Err(worldrunner_render_gpu::submission::SubmitError::Busy(_)) => return Ok(None),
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
            .map(|ready| ready.map(|(admission, output)| AdmittedFrame { admission, output }))
    }
}

trait SurfaceOps {
    type Frame;
    fn suspended(&self) -> bool;
    fn pending(&self) -> bool;
    /// Applies the pending transition. Returns whether the surface can admit a frame now.
    fn apply(&mut self) -> Result<bool, ViewerError>;
    fn acquire(&mut self, slot: usize) -> Result<Option<Self::Frame>, ViewerError>;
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
        if !surface.apply()? {
            return Ok(None);
        }
    }
    let admission = match flight.try_acquire() {
        Ok(admission) => admission,
        Err(AdmissionError::WouldBlock) => return Ok(None),
        Err(error) => return Err(ViewerError::Gpu(error.to_string())),
    };
    let Some(frame) = surface.acquire(admission.slot())? else {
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
    fn offscreen_frame(&mut self) -> Result<OutputFrame, ViewerError> {
        let config = self.execution.presenter.configuration();
        ensure_output(
            &mut self.execution.offscreen,
            &self.execution.authority,
            self.context.device(),
            [config.width, config.height],
            config.format,
        )?;
        self.execution
            .offscreen
            .as_ref()
            .map(|target| target.frame(false))
            .ok_or_else(|| ViewerError::Gpu("offscreen output was not allocated".into()))
    }

    /// The output ring's texture for admission `slot`, in the surface's current shape.
    fn ring_frame(&mut self, slot: usize) -> Result<OutputFrame, ViewerError> {
        let config = self.execution.presenter.configuration();
        let size = [config.width, config.height];
        let format = config.format;
        let ring = &mut self.execution.ring;
        if ring.len() <= slot {
            ring.resize_with(slot + 1, || None);
        }
        let texture = &mut ring[slot];
        ensure_output(
            texture,
            &self.execution.authority,
            self.context.device(),
            size,
            format,
        )?;
        texture
            .as_ref()
            .map(|target| target.frame(true))
            .ok_or_else(|| ViewerError::Gpu("ring output was not allocated".into()))
    }
}

pub(super) fn ensure_output(
    slot: &mut Option<super::target::OutputTexture>,
    authority: &SubmissionAuthority,
    device: &wgpu::Device,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> Result<(), ViewerError> {
    if slot.as_ref().is_some_and(|target| {
        [target.texture.width(), target.texture.height()] == size
            && target.texture.format() == format
    }) {
        return Ok(());
    }
    let texture = super::target::texture(authority.census(), device, size, format)?;
    let replacement = super::target::OutputTexture::new(texture, authority);
    if let Some(previous) = slot.replace(replacement) {
        previous.detach();
    }
    Ok(())
}

impl SurfaceOps for NativeSurface<'_> {
    type Frame = OutputFrame;
    fn suspended(&self) -> bool {
        self.execution.presenter.is_suspended()
    }
    fn pending(&self) -> bool {
        self.execution.presenter.has_pending_transition()
    }
    fn apply(&mut self) -> Result<bool, ViewerError> {
        let execution = &mut *self.execution;
        // Configuration needs the surface's drawables back, and a completed frame's may still
        // wait on the lane for its present.
        execution.wait_presented()?;
        match execution
            .presenter
            .apply_pending(self.context.device())
            .map_err(surface_error)?
        {
            AcquiredFrame::Recreate => {
                execution.replacement_needed = true;
                Ok(false)
            }
            _ => Ok(true),
        }
    }
    fn acquire(&mut self, slot: usize) -> Result<Option<Self::Frame>, ViewerError> {
        Ok(Some(match self.output {
            SurfaceOutput::Offscreen => self.offscreen_frame()?,
            SurfaceOutput::Drawable => self.ring_frame(slot)?,
        }))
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
