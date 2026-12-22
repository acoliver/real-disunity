//! Native screen pixels are composed over the final display output, never the HDR scene.
mod back_buffer;

#[cfg(test)]
pub(super) mod pass_counts {

    thread_local! {
        static OUTPUT: std::cell::RefCell<Option<wgpu::TextureView>> = const { std::cell::RefCell::new(None) };
        static PRESENT: std::cell::Cell<Option<wgpu::Operations<wgpu::Color>>> = const { std::cell::Cell::new(None) };
        static COUNTS: std::cell::Cell<[usize; 3]> = const { std::cell::Cell::new([0; 3]) };
    }

    pub(in crate::compositor) fn take() -> [usize; 3] {
        COUNTS.take()
    }

    pub(in crate::compositor) fn watch_output(view: &wgpu::TextureView) {
        OUTPUT.replace(Some(view.clone()));
        PRESENT.set(None);
    }

    pub(in crate::compositor) fn take_present() -> Option<wgpu::Operations<wgpu::Color>> {
        OUTPUT.take();
        PRESENT.take()
    }

    pub(super) fn observe_fullscreen_color(attachment: &wgpu::RenderPassColorAttachment<'_>) {
        if OUTPUT.with_borrow(|output| output.as_ref() == Some(attachment.view)) {
            PRESENT.set(Some(attachment.ops));
        }
    }

    pub(super) fn overlay() {
        let mut counts = COUNTS.get();
        counts[0] += 1;
        COUNTS.set(counts);
    }

    pub(super) fn blur() {
        let mut counts = COUNTS.get();
        counts[1] += 1;
        COUNTS.set(counts);
    }

    pub(super) fn filter() {
        let mut counts = COUNTS.get();
        counts[2] += 1;
        COUNTS.set(counts);
    }
}

use crate::draw::{DrawCount, SceneGpu, overlay::OverlayGpu, pass_statistics::PassCounter};
use crate::dynamic::OverlayPipelines;
use back_buffer::BackBuffer;
use std::ops::Range;
use std::sync::Arc;

#[cfg(all(feature = "test-support", target_os = "linux"))]
type EncodeResult<T> = Result<T, worldrunner_render_post::PostError>;
#[cfg(not(all(feature = "test-support", target_os = "linux")))]
type EncodeResult<T> = T;

struct Pipelines {
    size: [u32; 2],
    format: wgpu::TextureFormat,
    always: wgpu::RenderPipeline,
    tested: Option<wgpu::RenderPipeline>,
    stream: Option<(wgpu::BindGroupLayout, wgpu::RenderPipeline)>,
}

#[cfg(all(feature = "test-support", target_os = "linux"))]
pub struct OverlayOwnerSnapshot {
    pub layer_slot: usize,
    pub original_atlas: bool,
    pub stand_in: Option<crate::dynamic::StandInProvenance>,
    pub fallbacks: [(wgpu::Texture, wgpu::TextureView, wgpu::Sampler); 2],
    pub middle: (
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::Texture,
        wgpu::Sampler,
        super::overlay_trace::SamplerCreation,
    ),
    pub material_group: wgpu::BindGroup,
    pub distance_group: wgpu::BindGroup,
    pub pipeline: wgpu::RenderPipeline,
    pub index_buffer: wgpu::Buffer,
    pub output: wgpu::TextureView,
    pub output_backing: wgpu::Texture,
}

#[derive(Default)]
pub(super) struct OverlayStage {
    geometry: Option<Arc<OverlayGpu>>,
    counter: Option<PassCounter>,
    tested_counter: Option<PassCounter>,
    pipeline: Option<Pipelines>,
    depth: Option<wgpu::BindGroup>,
    back_buffer: Option<BackBuffer>,
}
impl super::FrameRenderer {
    /// Takes the frame's scene inputs: the stock surfaces the game replaces, the water, the
    /// overlay and the metadata depth. The replaced terrain's GPU resources follow the game's
    /// declaration here, so a frame that draws without the stock terrain allocates none of them.
    pub(crate) fn prepare_scene_inputs(
        &mut self,
        device: &wgpu::Device,
        scene: &SceneGpu,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        scene
            .set_terrain_surface_replaced(device, self.game.replaces.terrain_surface)
            .map_err(
                |error| worldrunner_render_post::FrameError::FeaturePreparation {
                    feature: "terrain pages",
                    reason: error.to_string(),
                },
            )?;
        self.prepare_metadata_depth(device, scene);
        self.bind_water_inputs(&scene.water_inputs, scene.pass_counters.water.clone());
        self.overlay.geometry.clone_from(&scene.overlay);
        self.overlay.counter = Some(scene.pass_counters.ui.clone());
        self.overlay.tested_counter = Some(scene.pass_counters.ui_depth_tested.clone());
        let Some(geometry) = &scene.overlay else {
            self.overlay.back_buffer = None;
            return Ok(());
        };
        let size = self.targets().config().output_extent();
        let format = self.output_format;
        if self.overlay.pipeline.as_ref().is_none_or(|p| {
            p.size != size || p.format != format || p.tested.is_some() != geometry.depth_test
        }) {
            let build = |depth| {
                crate::renderer::overlay::build(device, format, size, &geometry.layout, depth)
            };
            self.overlay.pipeline = Some(Pipelines {
                size,
                format,
                always: build(false),
                tested: geometry.depth_test.then(|| build(true)),
                stream: None,
            });
        }
        let pipelines = self
            .overlay
            .pipeline
            .as_mut()
            .expect("prepared overlay pipelines");
        if let Some(layout) = &geometry.stream_layout
            && pipelines
                .stream
                .as_ref()
                .is_none_or(|(old, _)| old != layout)
        {
            let stream = crate::renderer::overlay::build_stream(device, format, size, layout);
            pipelines.stream = Some((layout.clone(), stream));
        }
        self.overlay
            .prepare_back_buffer(device, &scene.instances.census)
            .map_err(
                |refusal| worldrunner_render_post::FrameError::FeaturePreparation {
                    feature: "UI back buffer",
                    reason: refusal.to_string(),
                },
            )?;
        Ok(())
    }

    /// Captures the staged fixture roles and owner-selected pass resources before tracing.
    #[cfg(all(feature = "test-support", target_os = "linux"))]
    pub fn overlay_owner_snapshot(
        &self,
        layer_slot: usize,
        output: &wgpu::TextureView,
    ) -> Option<OverlayOwnerSnapshot> {
        let geometry = self.overlay.geometry.as_ref()?;
        let roles = geometry.geometry.staged_overlay_roles(layer_slot)?;
        let pipeline = self.overlay.pipeline.as_ref()?.always.clone();
        let (texture, view, sampler, sampler_creation) = roles.middle;
        Some(OverlayOwnerSnapshot {
            layer_slot: roles.texture_slot,
            original_atlas: roles.original_atlas,
            stand_in: roles.stand_in,
            fallbacks: roles.fallbacks,
            middle: (
                texture.clone(),
                view.clone(),
                texture,
                sampler,
                sampler_creation,
            ),
            material_group: roles.material_group,
            distance_group: roles.distance_group,
            pipeline,
            index_buffer: (*roles.index_buffer).clone(),
            output: output.clone(),
            output_backing: output.texture().clone(),
        })
    }
}
impl OverlayStage {
    pub fn needs_depth(&self) -> bool {
        self.geometry.as_ref().is_some_and(|g| g.depth_test)
    }
    pub fn prepare_depth(
        &mut self,
        device: &wgpu::Device,
        snapshot: Option<&crate::water::snapshots::Snapshots>,
        frame: &crate::frame::FrameUniform,
    ) {
        self.depth = self.needs_depth().then(|| {
            super::overlay_depth::group(
                device,
                snapshot.expect("scheduled annotation depth").final_depth(),
                frame,
                self.pipeline.as_ref().expect("prepared overlay").size,
            )
        });
    }
    fn prepare_back_buffer(
        &mut self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
    ) -> Result<(), worldrunner_render_gpu::census::MemoryRefusal> {
        let geometry = self.geometry.as_ref().expect("prepared overlay geometry");
        let pipeline = self.pipeline.as_ref().expect("prepared overlay pipeline");
        let mut filters = geometry.geometry.overlay_filters().peekable();
        if filters.peek().is_none() {
            self.back_buffer = None;
            return Ok(());
        }
        if self
            .back_buffer
            .as_ref()
            .is_none_or(|b| b.size != pipeline.size || b.format != pipeline.format)
        {
            self.back_buffer = Some(BackBuffer::new(
                device,
                census,
                pipeline.size,
                pipeline.format,
                &geometry.layout,
            )?);
        }
        self.back_buffer
            .as_mut()
            .expect("prepared back buffer")
            .prepare(filters)?;
        Ok(())
    }

    pub(super) fn back_buffer_view(&self) -> Option<&wgpu::TextureView> {
        self.back_buffer.as_ref().map(|buffer| &buffer.view)
    }

    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        #[cfg(all(feature = "test-support", target_os = "linux"))] observation: Option<
            &super::overlay_trace::Encoding,
        >,
    ) -> EncodeResult<()> {
        let (mut count, mut tested) = (DrawCount::default(), DrawCount::default());
        if let Some(geometry) = &self.geometry {
            let buffer = self.back_buffer.as_ref();
            let display = buffer.map_or(output, |buffer| &buffer.view);
            let viewport = self
                .pipeline
                .as_ref()
                .expect("prepared overlay pipeline")
                .size;
            for (range, filter) in geometry.geometry.overlay_passes(viewport) {
                let blurred = filter.map(|filter| {
                    let buffer = buffer.expect("prepared back buffer");
                    (&buffer.composite, buffer.filter(encoder, filter))
                });
                let counts = self.encode_pass(
                    encoder,
                    display,
                    geometry,
                    range,
                    blurred,
                    #[cfg(all(feature = "test-support", target_os = "linux"))]
                    observation,
                );
                #[cfg(all(feature = "test-support", target_os = "linux"))]
                let counts = counts?;
                count.add(counts.0);
                tested.add(counts.1);
            }
            if let Some(buffer) = buffer {
                buffer.present(encoder, output);
            }
        }
        if let Some(mut frame) = worldrunner_render_gpu::submission::Publications::current() {
            if let Some(counter) = &self.counter {
                counter.stage(&mut frame, count);
            }
            if let Some(counter) = &self.tested_counter {
                counter.stage(&mut frame, tested);
            }
        }
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        return Ok(());
    }

    fn encode_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        geometry: &OverlayGpu,
        range: Range<usize>,
        blurred: Option<(&wgpu::RenderPipeline, &wgpu::BindGroup)>,
        #[cfg(all(feature = "test-support", target_os = "linux"))] observation: Option<
            &super::overlay_trace::Encoding,
        >,
    ) -> EncodeResult<(DrawCount, DrawCount)> {
        let pipelines = self.pipeline.as_ref().expect("prepared overlay pipeline");
        let descriptor = wgpu::RenderPassDescriptor {
            label: Some("native UI overlay after tone mapping"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        };
        let sampled_depth = self.depth.as_ref();
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        let witness = observation
            .map(|observation| observation.pass(encoder, &descriptor, sampled_depth))
            .transpose()?;
        #[cfg(test)]
        pass_counts::overlay();
        let mut pass = encoder.begin_render_pass(&descriptor);
        let counts = geometry.geometry.draw_overlay(
            &mut pass,
            OverlayPipelines {
                ordinary: &pipelines.always,
                depth: pipelines.tested.as_ref(),
                depth_group: sampled_depth,
                stream: pipelines.stream.as_ref().map(|(_, pipeline)| pipeline),
                blur: blurred,
            },
            pipelines.size,
            range,
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            witness.as_ref(),
        );
        drop(pass);
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        if let Some(witness) = witness {
            witness.finish(encoder)?;
        }
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        return Ok(counts);
        #[cfg(not(all(feature = "test-support", target_os = "linux")))]
        counts
    }
}
