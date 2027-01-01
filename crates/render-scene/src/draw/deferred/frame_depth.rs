use super::super::SceneGpu;
use worldrunner_render_post::{AttachmentView, FrameError, PassDeclaration, PassEntry, PassSlot};

/// The checked depth source available to a deferred G-buffer plan.
#[derive(Clone, Debug)]
pub(crate) struct GbufferFrame {
    pub size: [u32; 2],
    pub depth: Option<AttachmentView>,
}

impl GbufferFrame {
    pub(crate) fn from_passes(
        size: [u32; 2],
        passes: &[PassDeclaration],
        views: &[AttachmentView],
    ) -> Result<Self, FrameError> {
        let entry = PassEntry::new(PassSlot::DepthNormalPrepass);
        let pass = passes
            .iter()
            .find(|pass| pass.entry() == entry)
            .ok_or(FrameError::MissingPass(entry))?;
        let depth = pass
            .depth
            .as_ref()
            .filter(|depth| !depth.read_only && depth.store == wgpu::StoreOp::Store)
            .ok_or(FrameError::AttachmentContract(entry))?;
        let view = views
            .iter()
            .find(|view| view.resource() == depth.resource)
            .ok_or(FrameError::AttachmentView(depth.resource))?;
        if depth.format != view.format()
            || depth.size != size
            || depth.samples != 1
            || view.texture().sample_count() != 1
        {
            return Err(FrameError::AttachmentContract(entry));
        }
        Self::check_view(size, view)?;
        Ok(Self {
            size,
            depth: Some(view.clone()),
        })
    }

    pub(crate) fn from_metadata(
        size: [u32; 2],
        source: &crate::scene_metadata::SceneMetadata,
    ) -> Result<Self, FrameError> {
        let resource = source.depth_resource();
        let view = AttachmentView::new(resource, &source.depth)?;
        if source.size != size {
            return Err(FrameError::AttachmentView(resource));
        }
        Self::check_view(source.size, &view)?;
        Ok(Self {
            size: source.size,
            depth: Some(view),
        })
    }

    pub(crate) fn check_view(size: [u32; 2], view: &AttachmentView) -> Result<(), FrameError> {
        let texture = view.texture();
        let mip_size = [
            (texture.width() >> view.resource().mip).max(1),
            (texture.height() >> view.resource().mip).max(1),
        ];
        let format_ok = matches!(
            view.format(),
            wgpu::TextureFormat::Depth32Float | wgpu::TextureFormat::Depth32FloatStencil8
        );
        let usage = texture.usage();
        if !format_ok
            || mip_size != size
            || texture.sample_count() != 1
            || !usage.contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            || !usage.contains(wgpu::TextureUsages::TEXTURE_BINDING)
        {
            return Err(FrameError::AttachmentView(view.resource()));
        }
        Ok(())
    }
}

impl SceneGpu {
    pub(crate) fn prepare_shared_route_targets(
        &self,
        device: &wgpu::Device,
        frame: &GbufferFrame,
    ) -> Result<(), FrameError> {
        self.check_route_options()?;
        let Some(deferred) = self
            .deferred
            .as_ref()
            .filter(|route| route.route.frame_depth)
        else {
            return Err(FrameError::MissingPass(PassEntry::new(
                PassSlot::DeferredGbuffer,
            )));
        };
        deferred
            .prepare_targets(device, &self.instances.census, frame.size)
            .map_err(|error| deferred_gbuffer_error(&error))
    }

    pub(crate) fn plan_prefix_gbuffer(
        &self,
        device: &wgpu::Device,
        size: [u32; 2],
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        geometry: &mut worldrunner_render_post::FeatureDeclaration,
    ) -> Result<(), FrameError> {
        if !self.uses_frame_depth() {
            return Ok(());
        }
        self.check_route_options()?;
        let frame = GbufferFrame::from_passes(size, passes, views)?;
        let Some(deferred) = self
            .deferred
            .as_ref()
            .filter(|route| route.route.frame_depth)
        else {
            return Err(FrameError::MissingPass(PassEntry::new(
                PassSlot::DeferredGbuffer,
            )));
        };
        deferred
            .with_targets(device, &self.instances.census, size, |targets| {
                targets.schedule(frame.depth.as_ref(), passes, views, geometry);
            })
            .map_err(|error| deferred_gbuffer_error(&error))
    }

    pub(crate) fn uses_frame_depth(&self) -> bool {
        self.deferred
            .as_ref()
            .is_some_and(|deferred| deferred.route.frame_depth)
    }

    pub(crate) fn check_route_options(&self) -> Result<(), FrameError> {
        self.deferred
            .as_ref()
            .map_or(Ok(()), |deferred| deferred.route.check_options())
    }

    pub(crate) fn plan_route(
        &self,
        device: &wgpu::Device,
        frame: &GbufferFrame,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        declaration: &mut worldrunner_render_post::FeatureDeclaration,
    ) -> Result<(), FrameError> {
        self.check_route_options()?;
        let Some(deferred) = &self.deferred else {
            return Ok(());
        };
        if deferred.route.frame_depth {
            let depth = frame
                .depth
                .as_ref()
                .ok_or(FrameError::MissingPass(PassEntry::new(
                    PassSlot::DepthNormalPrepass,
                )))?;
            let entry = PassEntry::new(PassSlot::DepthNormalPrepass);
            if let Some(prepass) = passes.iter().find(|pass| pass.entry() == entry) {
                let declared = prepass
                    .depth
                    .as_ref()
                    .filter(|declared| {
                        !declared.read_only && declared.store == wgpu::StoreOp::Store
                    })
                    .ok_or(FrameError::AttachmentContract(entry))?;
                if declared.resource != depth.resource()
                    || declared.format != depth.format()
                    || declared.size != frame.size
                    || declared.samples != 1
                    || declared.samples != depth.texture().sample_count()
                {
                    return Err(FrameError::AttachmentContract(entry));
                }
                if !views.iter().any(|view| view.resource() == depth.resource()) {
                    return Err(FrameError::AttachmentView(depth.resource()));
                }
            }
            GbufferFrame::check_view(frame.size, depth)?;
            if views.iter().any(|view| {
                view.resource() == depth.resource() && view.texture() != depth.texture()
            }) {
                return Err(FrameError::AttachmentView(depth.resource()));
            }
        }
        deferred.plan(
            (device, &self.instances.census),
            frame,
            passes,
            views,
            declaration,
        )
    }

    pub(crate) fn prepare_frame_gbuffer(
        &mut self,
        pipelines: &crate::renderer::ScenePipelines,
        context: &worldrunner_render_post::PrepareContext<'_>,
        frame: &crate::frame::FrameUniform,
    ) -> Result<crate::renderer::depth::DepthMode, FrameError> {
        use crate::renderer::depth::DepthMode;
        if !self.uses_frame_depth() {
            return Ok(DepthMode::Independent);
        }
        let entry = PassEntry::new(PassSlot::DeferredGbuffer);
        let depth = context
            .pass(entry)?
            .depth
            .as_ref()
            .ok_or(FrameError::AttachmentContract(entry))?;
        let mode = match depth.format {
            wgpu::TextureFormat::Depth32Float => DepthMode::Independent,
            wgpu::TextureFormat::Depth32FloatStencil8 => DepthMode::Prepass,
            _ => return Err(FrameError::AttachmentContract(entry)),
        };
        if !context.completed_in_prefix(entry) {
            self.select_declared_frame(frame)?;
            self.objects
                .retain_declared_groups_in(&context.publications())
                .map_err(|error| FrameError::FeaturePreparation {
                    feature: "declared instance groups",
                    reason: error.to_string(),
                })?;
            self.prepare_gbuffer(pipelines, frame, mode)?;
        }
        Ok(mode)
    }
}

pub(super) fn deferred_gbuffer_error(error: &super::ProgramError) -> FrameError {
    FrameError::FeaturePreparation {
        feature: "deferred G-buffer",
        reason: error.to_string(),
    }
}
