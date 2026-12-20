use super::{
    FrameOutput, GpuContext, ViewerError,
    execution::{AdmittedFrame, OutputFrame, ReadyFrame, SurfaceExecution, SurfaceOutput},
};
use worldrunner_render_gpu::flight::{Admission, AdmissionError, CompletionTicket, FrameAdmission};
use worldrunner_render_gpu::submission::{PreparedFrame, SubmissionAuthority};
#[cfg(all(test, target_os = "linux"))]
mod test_hooks;

pub(super) enum Execution {
    Surface(Box<SurfaceExecution>),
    Offscreen {
        texture: wgpu::Texture,
        flight: FrameAdmission,
        authority: SubmissionAuthority,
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
            authority: context.submission().clone(),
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
            Self::Offscreen {
                texture, flight, ..
            } => {
                let admission = match flight.try_acquire() {
                    Ok(admission) => admission,
                    Err(AdmissionError::WouldBlock) => return Ok(None),
                    Err(error) => return Err(ViewerError::Gpu(error.to_string())),
                };
                Ok(Some(AdmittedFrame {
                    admission,
                    output: OutputFrame {
                        texture: texture.clone(),
                        presents: false,
                    },
                }))
            }
        }
    }
    fn check_owner(&self, prepared: &PreparedFrame) -> Result<(), ViewerError> {
        let authority = match self {
            Self::Surface(surface) => &surface.authority,
            Self::Offscreen { authority, .. } => authority,
        };
        if !prepared.belongs_to(authority) {
            return Err(ViewerError::Gpu(
                "prepared frame belongs to a different submission authority".into(),
            ));
        }
        Ok(())
    }
    /// Submits a frame; returns whether it presents.
    pub fn submit_prepared(
        &mut self,
        ready: ReadyFrame,
        prepared: PreparedFrame,
        context: &GpuContext,
    ) -> Result<(CompletionTicket, bool), ViewerError> {
        self.check_owner(&prepared)?;
        match self {
            Self::Surface(surface) => surface.submit_prepared(ready, prepared, context),
            Self::Offscreen { flight, .. } => flight
                .submit_prepared(ready.admission, prepared, None)
                .map(|ticket| (ticket, false))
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
                presents: false,
            },
        }))
    }
    /// Submits an encoded frame with the output it drew into. A windowed frame that got no
    /// drawable at submit was drawn offscreen.
    pub fn submit_frame(
        &mut self,
        windowed: bool,
        admission: Admission,
        frame: OutputFrame,
        prepared: PreparedFrame,
        context: &GpuContext,
    ) -> Result<(CompletionTicket, FrameOutput), ViewerError> {
        let (ticket, presented) =
            self.submit_prepared(ReadyFrame { admission, frame }, prepared, context)?;
        let output = if windowed && !presented {
            FrameOutput::Offscreen
        } else {
            FrameOutput::Presented
        };
        Ok((ticket, output))
    }
    /// Submits an offscreen frame, which never presents.
    #[cfg(test)]
    pub fn submit_prepared_now(
        &mut self,
        ready: ReadyFrame,
        prepared: PreparedFrame,
    ) -> Result<CompletionTicket, ViewerError> {
        self.check_owner(&prepared)?;
        match self {
            Self::Surface(_) => unreachable!("a surface frame submits with its context"),
            Self::Offscreen { flight, .. } => flight
                .submit_prepared(ready.admission, prepared, None)
                .map_err(|e| ViewerError::Gpu(e.to_string())),
        }
    }
    pub fn submit_capture(
        &self,
        ready: ReadyFrame,
        prepared: PreparedFrame,
    ) -> Result<CompletionTicket, ViewerError> {
        self.check_owner(&prepared)?;
        self.flight()
            .submit_prepared(ready.admission, prepared, None)
            .map_err(|e| ViewerError::Gpu(e.to_string()))
    }
    /// Whether the surface was lost and waits for main to hand over a replacement.
    pub fn surface_needed(&self) -> bool {
        match self {
            Self::Surface(surface) => surface.replacement_needed(),
            Self::Offscreen { .. } => false,
        }
    }
}
/// What a frame draws its output into, and whether submit presents it.
#[derive(Clone, Copy)]
pub(super) struct FrameTarget<'a> {
    pub(super) view: &'a wgpu::TextureView,
    pub(super) presents: bool,
}

pub(super) fn texture(
    device: &wgpu::Device,
    size: [u32; 2],
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    worldrunner_render_post::color_texture(device, "retained output", size, format)
}

#[cfg(test)]
mod authority_tests {
    use super::*;
    use worldrunner_render_gpu::submission::TransactionStatus;

    fn check_viewer_authority(recipe: bool) {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let viewer = SubmissionAuthority::new(queue.clone());
        let foreign = SubmissionAuthority::new(queue);
        let output = texture(&device, [1, 1], wgpu::TextureFormat::Rgba8Unorm);
        let mut execution = Execution::Offscreen {
            texture: output.clone(),
            authority: viewer.clone(),
            flight: FrameAdmission::new(1).unwrap(),
        };
        for lane in [&foreign, &viewer.clone()] {
            let ready = ReadyFrame {
                admission: execution.flight().try_acquire().unwrap(),
                frame: OutputFrame {
                    texture: output.clone(),
                    presents: false,
                },
            };
            let mut owner = None;
            let prepared = lane
                .prepare(&device, |_, frame| {
                    owner = Some(frame.clone());
                    Ok::<_, ()>(())
                })
                .unwrap();
            let result = if recipe {
                execution.submit_capture(ready, prepared)
            } else {
                execution.submit_prepared_now(ready, prepared)
            };
            let draw = owner.unwrap();
            if lane.same_authority(&foreign) {
                assert!(
                    matches!(result, Err(ViewerError::Gpu(_))),
                    "viewer accepted a foreign frame"
                );
                assert_eq!(draw.status(), TransactionStatus::Cancelled);
                assert_eq!(draw.submission_serial(), None);
                assert_eq!(foreign.submitted_serial(), 0);
            } else {
                let ticket = result.unwrap();
                ticket.wait(&device).unwrap();
                assert_eq!(draw.status(), TransactionStatus::Submitted);
                assert_eq!(draw.submission_serial(), Some(ticket.submitted().serial()));
                assert!(draw.authority().same_authority(&viewer));
            }
        }
    }

    #[test]
    fn plain_frame_rejects_foreign_authority_before_submit() {
        check_viewer_authority(false);
    }

    #[test]
    fn recipe_frame_rejects_foreign_authority_before_submit() {
        check_viewer_authority(true);
    }
}
