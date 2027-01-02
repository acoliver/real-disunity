//! Records the admitted frame's scene, presentation, and capture passes.
#[cfg(all(test, feature = "test-support", not(target_os = "linux")))]
use super::paired_finish;
use super::{
    Presentation, Renderer, Resident, SceneView, ViewerError, capture, game_screen, target,
};
#[cfg(all(test, feature = "test-support", target_os = "linux"))]
use super::{paired_overlay_roles, paired_preparation};
use worldrunner_render_gpu::submission::Publications;

impl Renderer {
    /// Encodes the admitted frame's output and prepares it for submission: the frame's
    /// game-screen and retained work, then the paired delivery's submit-boundary verification
    /// when a guarded dispatch recorded evidence for it.
    pub(super) fn encode_prepared(
        &mut self,
        view: &SceneView,
        target: target::FrameTarget<'_>,
        work: game_screen::ScreenWork<'_>,
        retained: Option<&mut capture::Products>,
        #[cfg(all(test, feature = "test-support", target_os = "linux"))] pre_take: Option<
            &paired_preparation::PreTake<'_>,
        >,
        #[cfg(all(test, feature = "test-support", target_os = "linux"))] evidence: &mut Option<
            paired_preparation::Recorded,
        >,
    ) -> Result<worldrunner_render_gpu::submission::PreparedFrame, ViewerError> {
        let prepared = self.encode_frame_preparation(
            view,
            target,
            retained,
            work,
            #[cfg(all(test, feature = "test-support", not(target_os = "linux")))]
            None,
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            pre_take.map(|pre_take| pre_take.request(evidence)),
        )?;
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        if let Some(pre_take) = pre_take {
            let recorded = evidence.as_ref().ok_or_else(|| {
                ViewerError::Driver("paired evidence missing at submit boundary".into())
            })?;
            pre_take.validate_roles(recorded)?;
            drop(prepared);
            let recorded = evidence
                .take()
                .expect("validated paired evidence remains present");
            return Err(paired_preparation::refuse_unverified(recorded));
        }
        Ok(prepared)
    }

    /// Records the admitted frame and prepares it for submission.
    pub(super) fn encode_frame_preparation(
        &mut self,
        view: &SceneView,
        target: target::FrameTarget<'_>,
        mut retained: Option<&mut capture::Products>,
        work: game_screen::ScreenWork<'_>,
        #[cfg(all(test, feature = "test-support", not(target_os = "linux")))]
        checked_finish_deadline: Option<std::time::Instant>,
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        paired_preparation_request: Option<paired_preparation::Request<'_>>,
    ) -> Result<worldrunner_render_gpu::submission::PreparedFrame, ViewerError> {
        #[cfg(all(test, feature = "test-support", not(target_os = "linux")))]
        reject_checked_finish_depth_fit(
            self.resident.depth_fitting_enabled(),
            checked_finish_deadline,
        )?;
        let fitted = self.fit_stock_scene(view, retained.as_deref_mut())?;
        let (device, authority) = (self.context.device(), self.context.submission());
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        let route = paired_preparation::route_parts(paired_preparation_request.as_ref());
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        let provisional = std::cell::Cell::new(None);
        let recording = FrameRecording {
            context: &self.context,
            view,
            target,
            fitted,
            frame: self.streaming.captures.next_frame(),
            resident: &mut self.resident,
            presentation: &mut self.presentation,
            game_screen: &mut self.game_screen,
            light: &mut self.light_capture,
            first_drawable: &mut self.first_drawable_capture,
        };
        let encode = |encoder: &mut wgpu::CommandEncoder, publications: &mut Publications| {
            recording.record(
                (encoder, publications),
                work,
                retained,
                #[cfg(all(test, feature = "test-support", target_os = "linux"))]
                route,
                #[cfg(all(test, feature = "test-support", target_os = "linux"))]
                &provisional,
            )
        };
        prepare_encoded_frame(
            device,
            authority,
            encode,
            #[cfg(all(test, feature = "test-support", not(target_os = "linux")))]
            checked_finish_deadline,
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            paired_preparation_request,
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            &provisional,
        )
    }
}

/// The parts of the renderer that record one admitted frame.
struct FrameRecording<'a> {
    context: &'a super::GpuContext,
    view: &'a SceneView,
    target: target::FrameTarget<'a>,
    /// Depth fitting already recorded the scene.
    fitted: bool,
    frame: u64,
    resident: &'a mut Resident,
    presentation: &'a mut Presentation,
    game_screen: &'a mut game_screen::Frames,
    light: &'a mut super::light_diagnostics::LightCaptures,
    first_drawable: &'a mut Option<super::readback::Capture>,
}

impl FrameRecording<'_> {
    /// Records the scene unless depth fitting did, then the presentation and capture passes.
    fn record(
        mut self,
        (encoder, publications): (&mut wgpu::CommandEncoder, &mut Publications),
        work: game_screen::ScreenWork<'_>,
        retained: Option<&mut capture::Products>,
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        mut route: paired_preparation::RouteParts<'_>,
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        provisional: &std::cell::Cell<Option<paired_preparation::Recorded>>,
    ) -> Result<(), ViewerError> {
        retain_output_lease(encoder, self.target)?;
        let _ = &publications;
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        let native_trace = if self.fitted {
            None
        } else {
            self.render_traced(encoder, publications, work, &mut route)?
        };
        #[cfg(not(all(test, feature = "test-support", target_os = "linux")))]
        if !self.fitted {
            self.begin_timing()?;
            self.render(encoder, work)?;
        }
        let (output, native_drawable) = (self.target.view, self.target.presents);
        let recording = OutputRecording {
            device: self.context.device(),
            resident: self.resident,
            presentation: self.presentation,
        };
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        if let Some(claim) = route.claim {
            provisional.set(Some(recording.paired(
                (claim, route.owner_layer_slot),
                (encoder, publications),
                output,
                retained,
                native_trace,
            )?));
            return Ok(());
        }
        recording.capture().encode_presented(
            encoder,
            output,
            retained,
            self.fitted,
            self.first_drawable.as_mut().filter(|_| native_drawable),
        )
    }

    fn begin_timing(&mut self) -> Result<(), ViewerError> {
        self.presentation
            .scheduler
            .begin_timing(self.frame)
            .map_err(|error| ViewerError::Gpu(error.to_string()))
    }

    fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        work: game_screen::ScreenWork<'_>,
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        paired: game_screen::PairedChecks<'_, '_>,
    ) -> Result<(), ViewerError> {
        self.game_screen.render(
            self.resident,
            game_screen::ScreenScene {
                context: self.context,
                view: self.view,
                targets: &self.presentation.targets,
                light: self.light,
            },
            encoder,
            self.presentation.scheduler.encoding(),
            work,
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            paired,
        )
    }

    /// Times and renders the scene, under the original trace when the route has a claim.
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    fn render_traced(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        publications: &Publications,
        work: game_screen::ScreenWork<'_>,
        route: &mut paired_preparation::RouteParts<'_>,
    ) -> Result<Option<paired_preparation::OriginalNative>, ViewerError> {
        self.begin_timing()?;
        let screen_route = route.screen_route;
        paired_preparation::render_screen(
            route.claim,
            encoder,
            publications,
            self.context.submission(),
            route.admission.take(),
            |encoder, admission| {
                self.render(
                    encoder,
                    work,
                    game_screen::PairedChecks {
                        admission,
                        route: screen_route,
                    },
                )
            },
        )
    }
}

fn retain_output_lease(
    encoder: &mut wgpu::CommandEncoder,
    target: target::FrameTarget<'_>,
) -> Result<(), ViewerError> {
    if let Some(lease) = target.lease {
        Publications::retain_lease(encoder, lease)
            .map_err(|error| ViewerError::Gpu(error.to_string()))?;
    }
    Ok(())
}

struct OutputRecording<'a> {
    device: &'a wgpu::Device,
    resident: &'a Resident,
    presentation: &'a mut Presentation,
}

impl OutputRecording<'_> {
    fn capture(&self) -> capture::Encoding<'_> {
        capture::Encoding {
            device: self.device,
            resident: self.resident,
            presentation: self.presentation,
        }
    }

    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    fn paired(
        self,
        (claim, layer_slot): (paired_preparation::Claim<'_>, Option<usize>),
        commands: (&mut wgpu::CommandEncoder, &Publications),
        output: &wgpu::TextureView,
        retained: Option<&mut capture::Products>,
        native_trace: Option<paired_preparation::OriginalNative>,
    ) -> Result<paired_preparation::Recorded, ViewerError> {
        let layer_slot = layer_slot.expect("paired claim has an owner layer slot");
        let owner = paired_overlay_roles::OwnerSnapshot::from_live(
            self.presentation
                .scheduler
                .encoding()
                .overlay_owner_snapshot(layer_slot, output),
        );
        claim.encode_output(
            commands,
            output,
            retained,
            native_trace,
            owner,
            &self.capture(),
        )
    }
}

#[cfg(all(test, feature = "test-support", not(target_os = "linux")))]
fn reject_checked_finish_depth_fit(
    depth_fitting_enabled: bool,
    deadline: Option<std::time::Instant>,
) -> Result<(), ViewerError> {
    if deadline.is_some() && depth_fitting_enabled {
        Err(ViewerError::UnsupportedScene(
            "paired finish with depth fitting",
        ))
    } else {
        Ok(())
    }
}

fn prepare_encoded_frame(
    device: &wgpu::Device,
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    encode: impl FnOnce(&mut wgpu::CommandEncoder, &mut Publications) -> Result<(), ViewerError>,
    #[cfg(all(test, feature = "test-support", not(target_os = "linux")))]
    checked_finish_deadline: Option<std::time::Instant>,
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    paired_preparation_request: Option<paired_preparation::Request<'_>>,
    #[cfg(all(test, feature = "test-support", target_os = "linux"))] provisional: &std::cell::Cell<
        Option<paired_preparation::Recorded>,
    >,
) -> Result<worldrunner_render_gpu::submission::PreparedFrame, ViewerError> {
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    if let Some(mut request) = paired_preparation_request {
        return paired_preparation::checked_prepare(
            device,
            authority,
            &mut request,
            provisional,
            encode,
        );
    }
    #[cfg(all(test, feature = "test-support", not(target_os = "linux")))]
    if let Some(deadline) = checked_finish_deadline {
        return paired_finish::checked_prepare(device, authority, deadline, encode);
    }
    authority
        .prepare(device, encode)
        .map_err(|error| match error {
            worldrunner_render_gpu::submission::PrepareError::Preparation(error) => error,
            error => ViewerError::Gpu(error.to_string()),
        })
}

#[cfg(test)]
mod ordinary_error_tests {
    use super::prepare_encoded_frame;
    use crate::ViewerError;
    use worldrunner_render_gpu::{
        census::{MemoryRefusal, ResourceClass},
        configuration::DriverAllocationError,
        submission::SubmissionAuthority,
    };
    use worldrunner_render_post::FrameError;

    fn prepare(
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
        encode: impl FnOnce(
            &mut wgpu::CommandEncoder,
            &mut worldrunner_render_gpu::submission::Publications,
        ) -> Result<(), ViewerError>,
    ) -> Result<worldrunner_render_gpu::submission::PreparedFrame, ViewerError> {
        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
        let provisional = std::cell::Cell::new(None);
        prepare_encoded_frame(
            device,
            authority,
            encode,
            #[cfg(all(test, feature = "test-support", not(target_os = "linux")))]
            None,
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            None,
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            &provisional,
        )
    }

    #[test]
    fn ordinary_prepare_preserves_typed_refusal_and_keeps_authority_usable() {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let authority = SubmissionAuthority::new(queue);
        let submitted = authority.submitted_serial();
        let refusal = MemoryRefusal {
            owner: "ordinary frame".into(),
            class: ResourceClass::Texture,
            bytes: 16,
            free: 8,
            cause: None,
        };
        let driver_failure = MemoryRefusal {
            cause: Some(DriverAllocationError::Internal("driver".into())),
            ..refusal.clone()
        };
        for (expected, capacity) in [(refusal, Some((16, 8))), (driver_failure, None)] {
            let result = prepare(&device, &authority, |_, _| {
                Err(ViewerError::Schedule(FrameError::Memory(expected.clone())))
            });
            let Err(error) = result else {
                panic!("ordinary preparation unexpectedly accepted a refused frame")
            };
            assert!(authority.is_idle());
            assert_eq!(authority.submitted_serial(), submitted);
            assert_eq!(error.capacity_refusal(), capacity, "{error:?}");
            let ViewerError::Schedule(FrameError::Memory(actual)) = error else {
                panic!("lost the typed schedule error: {error:?}")
            };
            assert_eq!(actual, expected);
        }

        drop(prepare(&device, &authority, |_, _| Ok(())).expect("authority remains usable"));
        assert_eq!(authority.submitted_serial(), submitted);
    }
}
