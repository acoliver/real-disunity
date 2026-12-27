use super::{Renderer, game_screen::ViewMisses, readback::Capture};
mod accumulation;
pub(super) mod advanced;
#[cfg(all(test, feature = "test-support"))]
mod paired_pending;
#[cfg(all(test, feature = "test-support"))]
pub(crate) use paired_pending::ExpectedPending;
mod products;
#[cfg(test)]
use crate::RetainedHost;
use crate::retained::CaptureCompletion;
#[cfg(feature = "test-support")]
use crate::{DisplayDiagnostic, DisplayDiagnosticError, DisplayDiagnosticSignature};
use crate::{RenderHost, RetainedCaptureProducts, ViewerError};
pub(super) use products::Products;
#[cfg(all(test, feature = "test-support", target_os = "linux"))]
pub(super) use products::{DisplayRoute, OrdinaryBacking};
use worldrunner_render_gpu::flight::CompletionTicket;
use worldrunner_render_scene::device::GpuContext;

struct Pending {
    id: u64,
    generation: u64,
    completion: CaptureCompletion,
    ticket: CompletionTicket,
    image: Products,
    record: Option<Box<dyn std::any::Any + Send>>,
    #[cfg(feature = "test-support")]
    display_points: Option<[[u32; 2]; 2]>,
}

impl Pending {
    fn deliver(
        &mut self,
        host: &mut RenderHost,
        products: RetainedCaptureProducts,
    ) -> Result<(), ViewerError> {
        let record = self.record.take();
        if !host.captures.accepts_result(self.id) {
            // Cancellation delivery must not publish a second result.
            return Ok(());
        }
        let sample = self.image.sample(self.completion.frame, 0, &self.ticket)?;
        if host.captures.recipes.contains_key(&self.id) {
            host.captures
                .complete_recipe(self.id, &self.completion, sample, products);
            host.captures.set_last_record(record);
            return Ok(());
        }
        let image = products
            .srgb8
            .ok_or_else(|| ViewerError::Driver("plain capture has no display image".into()))?;
        #[cfg(feature = "test-support")]
        if let Some(display) = &self.image.display {
            display.observe_delivery(&self.ticket);
        }
        #[cfg(feature = "test-support")]
        let display_diagnostic = self
            .display_points
            .map(|points| self.diagnose_display(points, &image))
            .transpose()?;
        host.captures.complete(
            self.id,
            self.generation,
            &self.completion,
            sample,
            image,
            #[cfg(feature = "test-support")]
            display_diagnostic,
        );
        host.captures.set_last_record(record);
        Ok(())
    }

    #[cfg(feature = "test-support")]
    fn diagnose_display(
        &self,
        points: [[u32; 2]; 2],
        image: &worldrunner_render_scene::offscreen::RgbaImage,
    ) -> Result<DisplayDiagnostic, ViewerError> {
        let display =
            self.image.display.as_ref().ok_or_else(|| {
                ViewerError::Driver("plain capture has no display readback".into())
            })?;
        let result = display
            .srgb8_extent()
            .ok_or(DisplayDiagnosticError::UnsupportedFormat)
            .and_then(|extent| DisplayDiagnosticSignature::sample(extent, points, image));
        Ok(DisplayDiagnostic::new(
            self.id,
            self.generation,
            self.completion.frame,
            &self.ticket,
            result,
        ))
    }
}

/// A retained capture the next frame takes, and the terrain its view still lacks.
#[derive(Default)]
pub(super) struct HostCapture {
    pub(super) request: Option<(u64, Products)>,
    pub(super) misses: ViewMisses,
}

impl Renderer {
    pub(super) fn prepare_host_capture(
        &mut self,
        host: Option<&mut RenderHost>,
        view: &worldrunner_render_scene::SceneView,
        output: super::execution::OutputShape,
    ) -> Result<HostCapture, ViewerError> {
        let Some(host) = host else {
            return Ok(HostCapture::default());
        };
        let readiness = self.retained_pages_ready(host, view)?;
        let request = self.streaming.captures.prepare(
            &self.context,
            host,
            output,
            &self.presentation.scheduler,
            readiness.pages_ready,
        )?;
        if let Some((id, _)) = &request {
            self.reject_stale_attachments(host, *id)?;
        }
        Ok(HostCapture {
            request,
            misses: readiness.misses,
        })
    }
}

#[derive(Default)]
pub(super) struct Captures {
    pending: Vec<Pending>,
    spare: Vec<Capture>,
    frame: u64,
    pub(super) active: Option<advanced::Active>,
    /// Keeps finished readbacks undelivered, so tests can render later frames first.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) readback_held: bool,
}
impl Captures {
    pub(super) fn next_frame(&self) -> u64 {
        self.frame
    }
    pub(super) fn advance_frame(&mut self) {
        self.frame += 1;
    }
    pub(super) fn is_pending(&self) -> bool {
        !self.pending.is_empty() || self.active.is_some()
    }

    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(super) fn startup_untouched(&self) -> bool {
        self.pending.is_empty() && self.spare.is_empty() && self.frame == 0 && self.active.is_none()
    }

    pub(super) fn prepare(
        &mut self,
        context: &GpuContext,
        host: &mut RenderHost,
        output: super::execution::OutputShape,
        scheduler: &worldrunner_render_scene::compositor::ConfiguredFrameRenderer,
        pages_ready: bool,
    ) -> Result<Option<(u64, Products)>, ViewerError> {
        if self.pending.len() == 3 {
            return Ok(None);
        }
        let Some(&(id, _, _)) = host.captures.waiting.iter().find(|r| {
            host.capture_ready(r, pages_ready)
                && !host
                    .captures
                    .recipes
                    .get(&r.0)
                    .is_some_and(crate::RetainedCaptureRecipe::accumulated)
        }) else {
            return Ok(None);
        };
        let scene = scheduler.targets().texture();
        let pool = host.capture_pool_bytes();
        host.captures
            .resize_reservation(
                id,
                [
                    output.size[0].max(scene.width()),
                    output.size[1].max(scene.height()),
                ],
                pool,
            )
            .map_err(|error| ViewerError::Driver(error.to_string()))?;
        let outputs = host
            .captures
            .recipes
            .get(&id)
            .map_or(&[crate::CaptureOutput::Srgb8][..], |recipe| {
                recipe.outputs()
            });
        let mut image = Products::new(context, output, scene, outputs, self.spare.pop())?;
        image.features(context, scheduler, outputs)?;
        Ok(Some((id, image)))
    }

    pub(super) fn submitted(
        &mut self,
        host: &mut RenderHost,
        image: Option<(u64, Products)>,
        ticket: CompletionTicket,
        completion: &CaptureCompletion,
        record: Option<Box<dyn std::any::Any + Send>>,
    ) -> Result<(), ViewerError> {
        self.advance_frame();
        if let Some((id, mut image)) = image {
            let waiting = &mut host.captures.waiting;
            let request = waiting
                .iter()
                .position(|r| r.0 == id)
                .and_then(|index| waiting.remove(index));
            let Some((_, generation, _)) = request else {
                return Err(ViewerError::Driver(
                    "submitted capture request is gone".into(),
                ));
            };
            #[cfg(feature = "test-support")]
            let display_points = host.captures.take_display_diagnostic(id);
            // The capture's maps may only be asked for once its frame is on the queue.
            ticket
                .submission()
                .map_err(|error| ViewerError::Gpu(error.to_string()))?;
            image.begin()?;
            self.pending.push(Pending {
                id,
                generation,
                completion: *completion,
                ticket,
                image,
                record,
                #[cfg(feature = "test-support")]
                display_points,
            });
        }
        Ok(())
    }

    /// Delivers the active accumulated capture once its last sample has been read.
    fn collect_accumulated(&mut self, host: &mut RenderHost) -> Result<(), ViewerError> {
        let Some(mut active) = self.active.take() else {
            return Ok(());
        };
        match active.collect(host) {
            Ok(Some(sample)) => active.finish(host, sample),
            unfinished => {
                self.active = Some(active);
                unfinished.map(|_| ())
            }
        }
    }

    pub(super) fn collect(&mut self, host: &mut RenderHost) -> Result<(), ViewerError> {
        if host.captures.waiting.is_empty() && self.active.is_some() {
            self.active = None;
            return Ok(());
        }
        self.collect_accumulated(host)?;
        let mut index = 0;
        #[cfg(any(test, feature = "test-support"))]
        if self.readback_held {
            return Ok(());
        }
        while index < self.pending.len() {
            let pending = &mut self.pending[index];
            if pending.ticket.is_complete()
                && let Some(image) = pending.image.try_read()?
            {
                let mut pending = self.pending.remove(index);
                pending.deliver(host, image)?;
                // The map and GPU ticket have both finished before slot reuse.
                if self.spare.len() < 3
                    && let Some(display) = pending.image.display
                {
                    self.spare.push(display);
                }
            } else {
                index += 1;
            }
        }
        Ok(())
    }
}

pub(super) struct Encoding<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) resident: &'a super::Resident,
    pub(super) presentation: &'a crate::presentation::Presentation,
}

impl Encoding<'_> {
    pub(super) fn encode_presented(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        retained: Option<&mut Products>,
        fitted: bool,
        drawable_capture: Option<&mut Capture>,
    ) -> Result<(), ViewerError> {
        self.presentation.present(encoder, output)?;
        self.encode(encoder, output, retained, fitted)?;
        if let Some(capture) = drawable_capture {
            capture.encode(encoder, output.texture())?;
        }
        Ok(())
    }

    pub(super) fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        retained: Option<&mut Products>,
        fitted: bool,
    ) -> Result<(), ViewerError> {
        if let Some(retained) = retained {
            if !fitted {
                retained.replay(
                    self.device,
                    encoder,
                    self.resident,
                    &self.presentation.scheduler,
                )?;
            }
            retained.encode(
                encoder,
                output.texture(),
                self.presentation.scheduler.targets().texture(),
            )?;
        }
        Ok(())
    }
}

impl Renderer {
    pub(crate) fn drain(&self) -> Result<(), ViewerError> {
        self.context
            .submission()
            .wait_submitted()
            .map_err(|error| ViewerError::Gpu(error.to_string()))?;
        self.context
            .device()
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .map_err(|error| ViewerError::Gpu(error.to_string()))?;
        self.check_errors()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod census_tests;

#[cfg(test)]
mod feature_tests;

#[cfg(test)]
mod specular_tests;

#[cfg(test)]
mod lighting_term_tests;

#[cfg(test)]
mod screen_tests;
