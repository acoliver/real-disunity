//! Native screen pixels are composed over the final display output, never the HDR scene.
use crate::draw::{SceneGpu, overlay::OverlayGpu, pass_statistics::PassCounter};
use std::rc::Rc;

#[cfg(all(feature = "test-support", target_os = "linux"))]
type EncodeResult = Result<(), worldrunner_render_post::PostError>;
#[cfg(not(all(feature = "test-support", target_os = "linux")))]
type EncodeResult = ();

struct Pipelines {
    size: [u32; 2],
    format: wgpu::TextureFormat,
    always: wgpu::RenderPipeline,
    tested: Option<wgpu::RenderPipeline>,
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
    geometry: Option<Rc<OverlayGpu>>,
    counter: Option<PassCounter>,
    tested_counter: Option<PassCounter>,
    pipeline: Option<Pipelines>,
    depth: Option<wgpu::BindGroup>,
}
impl super::FrameRenderer {
    pub(crate) fn prepare_scene_inputs(&mut self, device: &wgpu::Device, scene: &SceneGpu) {
        self.prepare_metadata_depth(device, scene);
        scene.set_terrain_surface_replaced(self.game.replaces.terrain_surface);
        self.bind_water_inputs(&scene.water_inputs, scene.pass_counters.water.clone());
        self.overlay.geometry.clone_from(&scene.overlay);
        self.overlay.counter = Some(scene.pass_counters.ui.clone());
        self.overlay.tested_counter = Some(scene.pass_counters.ui_depth_tested.clone());
        let Some(geometry) = &scene.overlay else {
            return;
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
            });
        }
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
            index_buffer: roles.index_buffer,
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
                &snapshot.expect("scheduled annotation depth").final_depth,
                frame,
                self.pipeline.as_ref().expect("prepared overlay").size,
            )
        });
    }
    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        #[cfg(all(feature = "test-support", target_os = "linux"))] observation: Option<
            &super::overlay_trace::Encoding,
        >,
    ) -> EncodeResult {
        let (mut count, mut tested) = Default::default();
        if let Some(geometry) = &self.geometry {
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
            let witness = if let Some(observation) = observation {
                Some(observation.pass(encoder, &descriptor, sampled_depth)?)
            } else {
                None
            };
            let mut pass = encoder.begin_render_pass(&descriptor);
            if let Some(depth) = sampled_depth {
                pass.set_bind_group(0, depth, &[]);
            }
            (count, tested) = geometry.geometry.draw_overlay(
                &mut pass,
                &pipelines.always,
                pipelines.size,
                pipelines.tested.as_ref(),
                #[cfg(all(feature = "test-support", target_os = "linux"))]
                witness.as_ref(),
            );
            drop(pass);
            #[cfg(all(feature = "test-support", target_os = "linux"))]
            if let Some(witness) = witness {
                witness.finish(encoder)?;
            }
        }
        if let Some(counter) = &self.counter {
            counter.record(count);
        }
        if let Some(counter) = &self.tested_counter {
            counter.record(tested);
        }
        #[cfg(all(feature = "test-support", target_os = "linux"))]
        return Ok(());
    }
}
