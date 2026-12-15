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
        work: game_screen::ScreenWork,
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
        work: game_screen::ScreenWork,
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
        let encode = |encoder: &mut wgpu::CommandEncoder,
                      publications: &mut Publications|
         -> Result<(), ViewerError> {
            let _ = &publications;
            #[cfg(all(test, feature = "test-support", target_os = "linux"))]
            let mut native_trace = None;
            if !fitted {
                self.presentation
                    .scheduler
                    .begin_timing(self.streaming.captures.next_frame())
                    .map_err(|error| ViewerError::Gpu(error.to_string()))?;
                let render = |encoder: &mut wgpu::CommandEncoder,
                              #[cfg(all(test, feature = "test-support", target_os = "linux"))]
                              admission: Option<
                    &paired_preparation::OriginalAdmission<'_>,
                >| {
                    self.game_screen.render(
                        &mut self.resident,
                        game_screen::ScreenScene {
                            context: &self.context,
                            view,
                            targets: &self.presentation.targets,
                            light: &mut self.light_capture,
                        },
                        encoder,
                        self.presentation.scheduler.encoding(),
                        work,
                        #[cfg(all(test, feature = "test-support", target_os = "linux"))]
                        game_screen::PairedChecks {
                            admission,
                            route: route.screen_route,
                        },
                    )
                };
                #[cfg(all(test, feature = "test-support", target_os = "linux"))]
                {
                    native_trace = paired_preparation::render_screen(
                        route.claim,
                        encoder,
                        publications,
                        authority,
                        route.admission,
                        render,
                    )?;
                }
                #[cfg(not(all(test, feature = "test-support", target_os = "linux")))]
                render(encoder)?;
            }
            let mut drawable = None;
            let (output, native_drawable) =
                target.view(&mut self.execution, &self.context, &mut drawable)?;
            let recording = OutputRecording {
                device,
                resident: &self.resident,
                presentation: &mut self.presentation,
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
                fitted,
                self.first_drawable_capture
                    .as_mut()
                    .filter(|_| native_drawable),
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
        .map_err(|error| ViewerError::Gpu(error.to_string()))
}
