//! The base passes of a shadowed scene frame: the shadow casters of the cascades being refreshed,
//! the opaque pass with its velocity attachment, the screen-space passes the frame adds and the
//! celestial pass, with the declaration of the feature that draws in them.
use crate::draw::GbufferFrame;
use worldrunner_render_post::{
    AttachmentView, FeatureDeclaration, PassDeclaration, PassSlot, ResourceRef,
};
use worldrunner_render_shadow::DepthMap;

use crate::shadows::ShadowError;

/// What [`ShadowSchedule::complete`] plans the rest of the frame from: the scene and the
/// pipelines selected for it, the device and the size of the target, the depth mode the
/// screen-space passes chose and whether relief cards reject against the Opaque depth.
#[derive(Clone, Copy)]
pub(crate) struct ScheduleCompletion<'a> {
    pub gpu: &'a crate::draw::SceneGpu,
    pub selected: &'a crate::renderer::ScenePipelines,
    pub device: &'a wgpu::Device,
    pub size: [u32; 2],
    pub depth_mode: crate::renderer::depth::DepthMode,
    pub card_reject: bool,
    pub encoder: &'a wgpu::CommandEncoder,
}

pub(crate) struct ShadowSchedule {
    pub mesh_alpha: bool,
    pub passes: Vec<PassDeclaration>,
    pub views: Vec<AttachmentView>,
    pub declaration: FeatureDeclaration,
}

impl ShadowSchedule {
    pub fn celestial(
        &mut self,
        gpu: &crate::draw::SceneGpu,
        device: &wgpu::Device,
        frame: &GbufferFrame,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        gpu.plan_celestial(
            device,
            frame.size,
            &mut self.passes,
            &mut self.views,
            &mut self.declaration,
        )?;
        gpu.plan_route(
            device,
            frame,
            &mut self.passes,
            &mut self.views,
            &mut self.declaration,
        )
    }

    /// Adds the velocity attachment, when the receivers write one, and the screen-space passes.
    pub fn screen_space(
        &mut self,
        scheduler: &crate::compositor::FrameRenderer,
        writes_velocity: bool,
        depth: crate::renderer::depth::DepthMode,
        source: Option<&AttachmentView>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let velocity = scheduler.velocity_attachment(writes_velocity)?;
        self.route_opaque_depth(scheduler, source)?;
        let opaque = self
            .passes
            .iter_mut()
            .find(|pass| pass.slot == PassSlot::Opaque)
            .expect("the schedule always has an opaque pass");
        if depth == crate::renderer::depth::DepthMode::Reuse {
            opaque.depth.as_mut().expect("opaque depth").load =
                worldrunner_render_post::AttachmentLoad::Load;
        }
        crate::compositor::declare_velocity(opaque, &mut self.views, velocity.as_ref())?;
        if let Some(screen) = &scheduler.ssao {
            crate::ssao::passes::geometry_declaration(&mut self.declaration, screen);
            if let Some(receiver) = &screen.receiver {
                self.declaration
                    .passes
                    .iter_mut()
                    .find(|pass| pass.slot == PassSlot::Opaque)
                    .expect("opaque feature")
                    .reads
                    .extend(receiver.resources());
            }
        }
        self.declaration
            .passes
            .iter_mut()
            .find(|feature| feature.slot == PassSlot::Opaque)
            .expect("opaque feature")
            .additional_color_formats = self
            .passes
            .iter()
            .find(|pass| pass.slot == PassSlot::Opaque)
            .expect("opaque pass")
            .additional_colors
            .iter()
            .map(|attachment| attachment.format)
            .collect();
        Ok(())
    }

    fn route_opaque_depth(
        &mut self,
        scheduler: &crate::compositor::FrameRenderer,
        source: Option<&AttachmentView>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let old = self
            .passes
            .iter()
            .find(|pass| pass.slot == PassSlot::Opaque)
            .and_then(|pass| pass.depth.as_ref())
            .expect("opaque depth")
            .resource;
        let view = self
            .views
            .iter_mut()
            .find(|view| view.resource() == old)
            .expect("scene depth view");
        let resource = scheduler.route_depth_resource(view, source)?;
        *view = view.with_resource(resource)?;
        let opaque = self
            .passes
            .iter_mut()
            .find(|pass| pass.slot == PassSlot::Opaque)
            .expect("the schedule always has an opaque pass");
        let depth = opaque.depth.as_mut().expect("opaque depth");
        depth.resource = resource;
        if source.is_some_and(|source| source.texture() == view.texture()) {
            depth.load = worldrunner_render_post::AttachmentLoad::Load;
        }
        Ok(())
    }

    /// Adds the screen-space passes, the relief cards' read of the Opaque depth when they
    /// reject against it, and the celestial pass.
    pub fn complete(
        &mut self,
        scheduler: &crate::compositor::FrameRenderer,
        completion: ScheduleCompletion<'_>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let ScheduleCompletion {
            gpu,
            selected,
            device,
            size,
            depth_mode,
            card_reject,
            encoder,
        } = completion;
        let frame = scheduler.gbuffer_frame(gpu, size, Some(encoder))?;
        self.screen_space(
            scheduler,
            selected.writes_velocity(),
            depth_mode,
            frame.depth.as_ref(),
        )?;
        if card_reject {
            debug_assert_eq!(depth_mode, crate::renderer::depth::DepthMode::Reuse);
            self.card_reject_depth();
        }
        let blend_depth_write = gpu.blend_depth_write();
        self.mesh_alpha = blend_depth_write.is_some();
        if let Some(depth_write) = blend_depth_write {
            self.declare_blends(depth_write);
        }
        self.celestial(gpu, device, &frame)
    }

    fn declare_blends(&mut self, depth_write: bool) {
        #[cfg(test)]
        crate::blend_work_tests::SHADOW_READ_LISTS.with(|n| n.set(n.get() + 1));
        let shadow_layers = self
            .views
            .iter()
            .map(AttachmentView::resource)
            .filter(|resource| resource.name == "shadow depth");
        super::base::declare_blends(
            depth_write,
            &mut self.passes,
            &mut self.declaration,
            shadow_layers,
        );
    }

    /// Attaches the Opaque depth read-only and declares the pass's sampled read of it, for
    /// relief cards that reject fragments behind the reused prepass depth. Only valid after
    /// [`Self::screen_space`] chose [`crate::renderer::depth::DepthMode::Reuse`], which loads
    /// the prepass depth and writes neither depth nor stencil.
    pub fn card_reject_depth(&mut self) {
        let depth = self
            .passes
            .iter_mut()
            .find(|pass| pass.slot == PassSlot::Opaque)
            .and_then(|pass| pass.depth.as_mut())
            .expect("opaque depth");
        debug_assert_eq!(depth.load, worldrunner_render_post::AttachmentLoad::Load);
        depth.read_only = true;
        let resource = depth.resource;
        self.declaration
            .passes
            .iter_mut()
            .find(|pass| pass.slot == PassSlot::Opaque)
            .expect("opaque feature")
            .reads
            .push(resource);
    }
    pub fn new(
        map: &DepthMap,
        color: &AttachmentView,
        depth: &AttachmentView,
        pipelines: &crate::renderer::ScenePipelines,
        refresh: [bool; 4],
        renderer: &crate::compositor::FrameRenderer,
    ) -> Result<Self, ShadowError> {
        let color_id = crate::compositor::attachment_resource("scene color", color);
        let depth_id = crate::compositor::attachment_resource("scene depth", depth);
        let mut passes = Vec::new();
        let mut views = Vec::new();
        let mut declaration = FeatureDeclaration::new(PassSlot::ShadowCasters(0));
        declaration.passes.clear();
        let mut opaque_feature = crate::compositor::SceneFeature::declaration(pipelines)
            .passes
            .remove(0);
        for index in 0..map.layers() {
            let shadow = ResourceRef {
                layer: index,
                ..ResourceRef::new("shadow depth")
            };
            let attachment = AttachmentView::new(shadow, map.texture())?;
            if !refresh[usize::try_from(index).expect("four cascades")] {
                views.push(attachment.with_retained_contents());
                opaque_feature.reads.push(shadow);
                continue;
            }
            let slot = PassSlot::ShadowCasters(index);
            let mut pass = PassDeclaration::new(slot);
            pass.depth = Some(crate::compositor::attachment(shadow, &attachment, true));
            passes.push(pass);
            views.push(attachment);
            let mut feature = FeatureDeclaration::new(slot).passes.remove(0);
            feature.depth_format = Some(wgpu::TextureFormat::Depth32Float);
            declaration.passes.push(feature);
            opaque_feature.reads.push(shadow);
        }
        let mut opaque = PassDeclaration::new(PassSlot::Opaque);
        opaque.color = Some(renderer.color_attachment(color_id, color));
        opaque.depth = Some(crate::compositor::attachment(depth_id, depth, true));
        passes.push(opaque);
        views.push(color.with_resource(color_id)?);
        views.push(depth.with_resource(depth_id)?);
        declaration.passes.push(opaque_feature);
        Ok(Self {
            mesh_alpha: false,
            passes,
            views,
            declaration,
        })
    }
}
