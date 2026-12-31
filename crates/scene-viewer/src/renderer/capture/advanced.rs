#[cfg(test)]
mod sample_tests;
use super::{Products, accumulation::Accumulation};
#[cfg(test)]
use crate::RetainedHost;
use crate::renderer::{Renderer, game_screen::ViewMisses};
use crate::retained::CaptureCompletion;
use crate::retained::offscreen_slot::Settlement;
use crate::{RenderHost, RetainedCaptureRecipe, ViewerError};
use std::time::Duration;
use worldrunner_render_gpu::flight::CompletionTicket;
use worldrunner_render_scene::{SceneView, Viewport};

pub(in crate::renderer) struct Active {
    id: u64,
    frame: u64,
    scene: Option<worldrunner_render_scene::draw::SceneStatistics>,
    temporal_history_reset: crate::TemporalHistoryReset,
    time: Duration,
    view: SceneView,
    size: Viewport,
    recipe: RetainedCaptureRecipe,
    sample: u32,
    accumulation: Accumulation,
    record: Option<Box<dyn std::any::Any + Send>>,
    pending: Option<(Products, CompletionTicket, u64)>,
}
impl Active {
    pub(super) fn collect(
        &mut self,
        host: &mut RenderHost,
    ) -> Result<Option<crate::RetainedCaptureSample>, ViewerError> {
        let Some((image, ticket, frame)) = &mut self.pending else {
            return Ok(None);
        };
        if !ticket.is_complete() {
            return Ok(None);
        }
        let finished_request =
            if self.sample + 1 == self.recipe.temporal_samples() {
                let waiting = &host.captures.waiting;
                let index = waiting.iter().position(|r| r.0 == self.id);
                Some(index.ok_or_else(|| {
                    ViewerError::Driver("accumulated capture request is gone".into())
                })?)
            } else {
                None
            };
        let Some(products) = image.try_read()? else {
            return Ok(None);
        };
        let sample = image.sample(*frame, self.sample, ticket)?;
        self.accumulation.add(&products)?;
        self.pending = None;
        self.sample += 1;
        let Some(index) = finished_request else {
            return Ok(None);
        };
        host.captures.waiting.remove(index);
        Ok(Some(sample))
    }
    pub(super) fn finish(
        self,
        host: &mut RenderHost,
        sample: crate::RetainedCaptureSample,
    ) -> Result<(), ViewerError> {
        let scene = self.scene.ok_or_else(|| {
            ViewerError::Driver("accumulated capture has no submitted sample".into())
        })?;
        let products = self.accumulation.finish()?;
        host.present_captured_pick(self.view.resolved_view());
        host.captures.complete_recipe(
            self.id,
            &CaptureCompletion {
                frame: self.frame,
                time: self.time,
                scene,
                temporal_history_reset: self.temporal_history_reset,
            },
            sample,
            products,
        );
        host.captures.set_last_record(self.record);
        Ok(())
    }
}
fn no_active_recipe() -> ViewerError {
    ViewerError::Driver("no accumulated capture is active".into())
}

impl Renderer {
    /// Returns None when ordinary frame execution should continue.
    pub(in crate::renderer) fn render_recipe(
        &mut self,
        host: &mut RenderHost,
    ) -> Result<Option<bool>, ViewerError> {
        if self.streaming.captures.active.is_none() {
            match self.start_queued_recipe(host)? {
                Some(true) => {}
                Some(false) => return Ok(Some(false)),
                None => return Ok(None),
            }
        }
        match self.submit_recipe_sample(host) {
            Ok(submitted) => Ok(Some(submitted)),
            Err(error) if self.record_capacity_refusal(&error) => Ok(Some(false)),
            Err(error) => Err(error),
        }
    }

    fn start_queued_recipe(&mut self, host: &mut RenderHost) -> Result<Option<bool>, ViewerError> {
        if !host.captures.has_waiting_accumulated_recipe() {
            return Ok(None);
        }
        if host.offscreen.is_none() {
            self.publish_retained(host)?;
        }
        let Some(view) = host.view()? else {
            return Ok(Some(false));
        };
        let pages = self.retained_pages_ready(host, &view)?.pages_ready;
        let request = host
            .captures
            .waiting
            .iter()
            .find(|r| host.capture_ready(r, pages));
        let Some(&(id, _, _)) = request else {
            return Ok(None);
        };
        let Some(recipe) = host
            .captures
            .recipes
            .get(&id)
            .filter(|r| r.accumulated())
            .cloned()
        else {
            return Ok(None);
        };
        self.start_recipe(host, &view, id, recipe)?;
        Ok(Some(true))
    }

    fn start_recipe(
        &mut self,
        host: &mut RenderHost,
        view: &SceneView,
        id: u64,
        recipe: RetainedCaptureRecipe,
    ) -> Result<(), ViewerError> {
        let pool = host.capture_pool_bytes();
        host.captures
            .resize_reservation(id, host.size(), pool)
            .map_err(|error| ViewerError::Driver(error.to_string()))?;
        let size = Viewport {
            width: host.size()[0],
            height: host.size()[1],
        };
        self.streaming.captures.active = Some(Active {
            id,
            frame: self.streaming.captures.next_frame(),
            scene: None,
            temporal_history_reset: crate::TemporalHistoryReset::None,
            time: self.clock.time(),
            view: *view,
            size,
            accumulation: Accumulation::new(size, &recipe),
            recipe,
            sample: 0,
            record: None,
            pending: None,
        });
        Ok(())
    }
    fn submit_recipe_sample(&mut self, host: &mut RenderHost) -> Result<bool, ViewerError> {
        let active = self
            .streaming
            .captures
            .active
            .as_ref()
            .ok_or_else(no_active_recipe)?;
        if active.pending.is_some() {
            return Ok(false);
        }
        let id = active.id;
        let factor = active.recipe.supersample();
        let size = Viewport {
            width: active.size.width * factor,
            height: active.size.height * factor,
        };
        let _ = crate::presentation::Extents::for_device(
            [size.width, size.height],
            self.context.device(),
        )?;
        let view = active
            .view
            .with_raster_sample(size, active.recipe.jitter_offset(active.sample))?;
        let time = active.recipe.subframe_time(active.time, active.sample);
        let outputs = active.recipe.outputs().to_vec();
        self.presentation
            .resize_recipe(&self.context, size, active.recipe.native_rcas())?;
        let Some(ready) = self.execution.acquire_capture(
            &self.context,
            [size.width, size.height],
            self.presentation.output_format(),
        )?
        else {
            return Ok(false);
        };
        self.presentation
            .scheduler
            .encoding()
            .set_world_procedural_frame(host.world_procedural.clone());
        self.apply_retained_shadow_policy(host)?;
        let readiness = self.retained_pages_ready(host, &view)?;
        let waits_pages =
            !readiness.pages_ready && host.captures.waiting.iter().any(|r| r.0 == id && r.2);
        let waits_geometry = host.captures.geometry.contains(&id) && !host.captures.geometry_ready;
        self.prepare_camera_history(host);
        self.resident.select_frame_slot(ready.admission.slot());
        self.presentation
            .scheduler
            .select_frame_slot(ready.admission.slot());
        self.frame_time = time;
        self.presentation.scheduler.set_frame_time(time);
        if waits_pages || waits_geometry {
            let submitted = self.warm_recipe_pages(host, &view, ready, readiness.misses)?;
            if submitted {
                self.submitted_camera_history(host);
            }
            return Ok(submitted);
        }
        self.encode_recipe_sample(host, &view, ready, outputs.as_slice(), readiness.misses)
    }
    fn encode_recipe_sample(
        &mut self,
        host: &mut RenderHost,
        view: &SceneView,
        ready: crate::renderer::execution::ReadyFrame,
        outputs: &[crate::CaptureOutput],
        misses: ViewMisses,
    ) -> Result<bool, ViewerError> {
        host.game_facts.current = false;
        let (mut image, ticket, frame, history_reset) =
            self.encode_recipe_image(host, view, ready, outputs, misses)?;
        self.record_recipe_submission(host, frame, history_reset)?;
        // The capture's maps may only be asked for once its frame is on the queue.
        ticket
            .submission()
            .map_err(|error| ViewerError::Gpu(error.to_string()))?;
        image.begin()?;
        host.captures.submitted_sample = Some(frame);
        self.streaming
            .captures
            .active
            .as_mut()
            .ok_or_else(no_active_recipe)?
            .pending = Some((image, ticket, frame));
        Ok(true)
    }

    fn encode_recipe_image(
        &mut self,
        host: &mut RenderHost,
        view: &SceneView,
        mut ready: crate::renderer::execution::ReadyFrame,
        outputs: &[crate::CaptureOutput],
        misses: ViewMisses,
    ) -> Result<(Products, CompletionTicket, u64, crate::TemporalHistoryReset), ViewerError> {
        let mut image = Products::new(
            &self.context,
            crate::renderer::execution::OutputShape::of(&ready.frame.texture),
            self.presentation.scheduler.targets().texture(),
            outputs,
            None,
        )?;
        let output = ready
            .frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.offer_host_screens(Some(&*host))?;
        let (mut offscreen, mut settlement) = host.offscreen.take();
        let encoded = self
            .encode_frame(
                view,
                &mut offscreen,
                crate::renderer::target::FrameTarget {
                    view: &output,
                    lease: Some(&ready.frame.lease),
                    presents: false,
                },
                Some(&mut image),
                misses,
            )
            .inspect(|_| ready.frame.detach_owner())
            .and_then(|prepared| self.execution.submit_capture(ready, prepared));
        if let Err(error) = &encoded
            && self.record_capacity_refusal(error)
        {
            self.put_back_capacity_refused(host, offscreen.take(), settlement.take());
            return Err(encoded.unwrap_err());
        }
        let ticket = Settlement::finish(settlement, encoded)?;
        self.game_screen.submitted(ticket.submitted().serial());
        self.submitted_camera_history(host);
        Ok((
            image,
            ticket,
            self.streaming.captures.next_frame(),
            self.temporal_history_reset(),
        ))
    }

    fn record_recipe_submission(
        &mut self,
        host: &mut RenderHost,
        frame: u64,
        history_reset: crate::TemporalHistoryReset,
    ) -> Result<(), ViewerError> {
        let active = self
            .streaming
            .captures
            .active
            .as_ref()
            .ok_or_else(no_active_recipe)?;
        let (id, ordinal) = (active.id, active.sample);
        let returns = self.presentation.scheduler.game_submitted(
            worldrunner_render_scene::compositor::GameSubmission {
                generation: host.readiness.published,
                frame,
                kind: worldrunner_render_scene::compositor::GameSubmissionKind::Sample {
                    capture: id,
                    ordinal,
                },
            },
        );
        let record = host.accept_game_returns(returns);
        self.streaming.captures.advance_frame();
        let scene = self.scene_statistics();
        let active = self
            .streaming
            .captures
            .active
            .as_mut()
            .ok_or_else(no_active_recipe)?;
        active.record = record;
        if active.sample == 0 {
            active.frame = frame;
            active.scene = Some(scene);
            active.temporal_history_reset = history_reset;
        }
        Ok(())
    }
    fn warm_recipe_pages(
        &mut self,
        host: &mut RenderHost,
        view: &SceneView,
        mut ready: crate::renderer::execution::ReadyFrame,
        misses: ViewMisses,
    ) -> Result<bool, ViewerError> {
        host.game_facts.current = false;
        let output = ready
            .frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.offer_host_screens(Some(&*host))?;
        let (mut offscreen, mut settlement) = host.offscreen.take();
        let encoded = self
            .encode_frame(
                view,
                &mut offscreen,
                crate::renderer::target::FrameTarget {
                    view: &output,
                    lease: Some(&ready.frame.lease),
                    presents: false,
                },
                None,
                misses,
            )
            .inspect(|_| ready.frame.detach_owner())
            .and_then(|prepared| self.execution.submit_capture(ready, prepared));
        if let Err(error) = &encoded
            && self.record_capacity_refusal(error)
        {
            self.put_back_capacity_refused(host, offscreen.take(), settlement.take());
            return Err(encoded.unwrap_err());
        }
        let ticket = Settlement::finish(settlement, encoded)?;
        self.game_screen.submitted(ticket.submitted().serial());
        let frame = self.streaming.captures.next_frame();
        let returns = self.presentation.scheduler.game_submitted(
            worldrunner_render_scene::compositor::GameSubmission {
                generation: host.readiness.published,
                frame,
                kind: worldrunner_render_scene::compositor::GameSubmissionKind::Warmup,
            },
        );
        let _record = host.accept_game_returns(returns);
        self.streaming.captures.advance_frame();
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
