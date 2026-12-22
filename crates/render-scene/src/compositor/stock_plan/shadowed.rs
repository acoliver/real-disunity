//! The base passes of a shadowed scene frame: the shadow casters of the cascades being refreshed,
//! the opaque pass with its velocity attachment, the screen-space passes the frame adds and the
//! celestial pass, with the declaration of the feature that draws in them.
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
        size: [u32; 2],
    ) -> Result<(), worldrunner_render_post::FrameError> {
        gpu.plan_celestial(
            device,
            size,
            &mut self.passes,
            &mut self.views,
            &mut self.declaration,
        );
        gpu.plan_gbuffer(
            device,
            size,
            &mut self.passes,
            &mut self.views,
            &mut self.declaration,
        )
        .map_err(
            |error| worldrunner_render_post::FrameError::FeaturePreparation {
                feature: "deferred G-buffer",
                reason: error.to_string(),
            },
        )
    }

    /// Adds the velocity attachment, when the receivers write one, and the screen-space passes.
    pub fn screen_space(
        &mut self,
        scheduler: &crate::compositor::FrameRenderer,
        writes_velocity: bool,
        depth: crate::renderer::depth::DepthMode,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let velocity = scheduler.velocity_attachment(writes_velocity)?;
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
        let resource = scheduler.scene_depth_resource(view);
        *view = view.with_resource(resource)?;
        self.passes
            .iter_mut()
            .find(|pass| pass.slot == PassSlot::Opaque)
            .and_then(|pass| pass.depth.as_mut())
            .expect("opaque depth")
            .resource = resource;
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
        } = completion;
        self.screen_space(scheduler, selected.writes_velocity(), depth_mode)?;
        if depth_mode == crate::renderer::depth::DepthMode::Reuse {
            let opaque_depth = self
                .passes
                .iter()
                .find(|pass| pass.slot == PassSlot::Opaque)
                .and_then(|pass| pass.depth.clone());
            if let Some(mut depth) = opaque_depth {
                depth.load = worldrunner_render_post::AttachmentLoad::Load;
                if let Some(lighting) = self
                    .passes
                    .iter_mut()
                    .find(|pass| pass.slot == PassSlot::DeferredLighting)
                {
                    lighting.depth = Some(depth.clone());
                    if let Some(feature) = self
                        .declaration
                        .passes
                        .iter_mut()
                        .find(|feature| feature.slot == PassSlot::DeferredLighting)
                    {
                        feature.depth_format = Some(depth.format);
                    }
                }
            }
        }
        if card_reject {
            debug_assert_eq!(depth_mode, crate::renderer::depth::DepthMode::Reuse);
            self.card_reject_depth();
        }
        let blend_depth_write = gpu.blend_depth_write();
        self.mesh_alpha = blend_depth_write.is_some();
        if let Some(depth_write) = blend_depth_write {
            self.declare_blends(depth_write);
        }
        self.celestial(gpu, device, size)?;
        Ok(())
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
