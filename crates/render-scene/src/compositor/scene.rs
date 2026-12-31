use super::offscreen::{PlayerWork, encode_player_work};
use super::pass_plan::PassPlanMut;
use super::{FrameRenderer, PrefixScene, attachment, attachment_resource};
use std::borrow::Cow;
use worldrunner_render_post::{
    AttachmentView, FeatureDeclaration, FrameError, FramePlan, PassDeclaration, PassSlot,
    PreparedFeature,
};

pub(crate) struct SceneFeature<'a> {
    pub(crate) publications: crate::draw::DrawPublications,
    pub(crate) lighting_inputs: Option<crate::draw::deferred::lighting_inputs::LightingInputs>,
    pub gpu: &'a mut crate::draw::SceneGpu,
    /// Borrowed by the depth prefix, which selects nothing; owned by the stock scene, which
    /// selects its pipelines for the frame's depth mode and outlives the renderer borrow.
    pub pipelines: Cow<'a, crate::renderer::ScenePipelines>,
    pub frame: crate::frame::FrameUniform,
    pub screen: Option<crate::scene_metadata::Geometry>,
    /// Admitted player program draws, recorded after the stock opaque draw. Present only
    /// without screen-space passes, so the early returns below never skip them.
    pub programs: Option<worldrunner_render_program::runtime::AdmittedPrograms>,
    pub contour: Option<crate::draw::ContourDraw>,
    pub(crate) gbuffer_mode: crate::renderer::depth::DepthMode,
}
impl SceneFeature<'_> {
    pub fn declaration(pipelines: &crate::renderer::ScenePipelines) -> FeatureDeclaration {
        let mut declaration = FeatureDeclaration::new(PassSlot::Opaque);
        declaration.passes[0].color_format = Some(pipelines.color_format);
        declaration.passes[0].samples = pipelines.samples;
        declaration.passes[0].depth_format = Some(pipelines.depth.format());
        declaration
    }
}
const _: () = worldrunner_render_post::assert_send_sync::<SceneFeature<'static>>();
impl PreparedFeature for SceneFeature<'_> {
    fn prepare(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<(), FrameError> {
        self.gpu.refuse_multisampled_route(self.pipelines.samples)?;
        self.gbuffer_mode =
            self.gpu
                .prepare_frame_gbuffer(&self.pipelines, context, &self.frame)?;
        if let Some(lighting_inputs) = &self.lighting_inputs
            && self.gpu.has_deferred_lighting()
        {
            self.gpu
                .prepare_deferred_lighting(
                    &self.pipelines,
                    (
                        self.pipelines.color_format,
                        self.pipelines.depth.format(),
                        self.pipelines.samples,
                    ),
                    lighting_inputs,
                    context,
                )
                .map_err(|error| FrameError::FeaturePreparation {
                    feature: "deferred lighting",
                    reason: error.to_string(),
                })?;
        }
        self.gpu
            .prepare_borrowed_instances(context)
            .map_err(worldrunner_render_post::FrameError::Memory)?;
        Ok(())
    }
    fn commit(&mut self, context: &mut worldrunner_render_post::PrepareContext<'_>) {
        self.publications.install(
            context,
            crate::draw::PassInstallation::Absent,
            self.screen.is_some(),
            self.gpu.ssao,
        );
        self.gpu.commit_borrowed_instances(context);
        self.gpu.commit_frame(context, self.frame);
        self.gpu.prepare_view_compaction(context, None, &self.frame);
    }
    fn finish_draws(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
        drawn: worldrunner_render_post::DrawRecords,
    ) {
        let mut frame = context.publications();
        // Metadata-only prefixes retain the previous colour pass's published draw results.
        let mut opaque_drawn = false;
        for (entry, drawn) in drawn.into_typed::<crate::draw::SceneDrawn>() {
            if entry.slot() == PassSlot::Opaque
                && matches!(drawn, crate::draw::SceneDrawn::Colour { .. })
            {
                opaque_drawn = true;
                let earlier = self.publications.earlier_passes();
                self.gpu.reset_pass_statistics(&mut frame, earlier);
            }
            self.publications.stage(&mut frame, self.gpu, drawn);
        }
        if opaque_drawn {
            self.publications.publish(context, self.gpu);
        }
    }
    fn draw(
        &self,
        context: &worldrunner_render_post::DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        if context.slot == PassSlot::ContourIds {
            return self
                .gpu
                .draw_contours(pass, self.contour.as_ref().expect("declared contour pass"))
                .into();
        }
        if context.slot == PassSlot::Celestial {
            self.gpu.draw_celestial(pass);
            return worldrunner_render_post::DrawRecord::none();
        }
        #[cfg(test)]
        crate::scene_metadata::record_pass(context.slot);
        if context.slot == PassSlot::DeferredGbuffer {
            return self
                .gpu
                .record_gbuffer(pass, &self.pipelines, self.gbuffer_mode);
        }
        if context.slot == PassSlot::DeferredLighting {
            return self.gpu.draw_deferred_lighting(pass).into();
        }
        if let Some(drawn) = self.draw_metadata(context.slot, pass) {
            return match drawn {
                Ok(drawn) => worldrunner_render_post::DrawRecord::new(drawn),
                Err(error) => worldrunner_render_post::DrawRecord::failed(error),
            };
        }
        if context.slot == PassSlot::TransparentAlpha {
            let pipelines = self
                .screen
                .as_ref()
                .and_then(|screen| screen.forward.as_ref())
                .map_or(self.pipelines.as_ref(), |(forward, group)| {
                    if forward.alpha_uses_environment() {
                        pass.set_bind_group(3, group, &[]);
                    }
                    forward
                });
            let light_statistics = self.gpu.draw_blends(pass, pipelines);
            return worldrunner_render_post::DrawRecord::new(crate::draw::SceneDrawn::Blends {
                light_statistics,
            });
        }
        if let Some(screen) = &self.screen {
            if let Some((pipelines, group)) = &screen.forward {
                pass.set_bind_group(3, group, &[]);
                return match self.gpu.draw_color(pass, pipelines, None) {
                    Ok(drawn) => {
                        worldrunner_render_post::DrawRecord::new(self.gpu.colour_drawn(drawn))
                    }
                    Err(error) => worldrunner_render_post::DrawRecord::failed(error),
                };
            }
            pass.set_bind_group(3, &screen.ambient, &[]);
        }
        let drawn = match self.gpu.draw_color(pass, &self.pipelines, None) {
            Ok(drawn) => drawn,
            Err(error) => return worldrunner_render_post::DrawRecord::failed(error),
        };
        if let Some(programs) = self
            .programs
            .as_ref()
            .filter(|_| context.slot == PassSlot::Opaque)
        {
            programs.record(pass);
        }
        worldrunner_render_post::DrawRecord::new(self.gpu.colour_drawn(drawn))
    }
}

impl SceneFeature<'_> {
    fn draw_metadata(
        &self,
        slot: PassSlot,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Option<Result<crate::draw::SceneDrawn, worldrunner_render_post::FrameError>> {
        let screen = self.screen.as_ref()?;
        (slot == PassSlot::DepthNormalPrepass).then(|| {
            self.gpu
                .draw_prepass(pass, screen.prepass_pipelines(), &screen.group)
                .map(crate::draw::SceneDrawn::Prepass)
        })
    }
}

/// Prepares the terrain and object silhouettes drawn by the metadata prepass.
pub(super) fn prepare_metadata(
    gpu: &crate::draw::SceneGpu,
    frame: &crate::frame::FrameUniform,
    screen: &crate::scene_metadata::Geometry,
) -> Result<(), FrameError> {
    prepare_geometry(gpu, frame, screen.prepass_pipelines())
}

fn prepare_geometry(
    gpu: &crate::draw::SceneGpu,
    frame: &crate::frame::FrameUniform,
    pipelines: &crate::renderer::ScenePipelines,
) -> Result<(), FrameError> {
    gpu.prepare_terrain(pipelines, frame)?;
    gpu.prepare_objects(pipelines, frame)
}

/// Prepares the passes of a complete scene before they open, where a refusal is still an error.
fn prepare_scene_pipelines(
    gpu: &crate::draw::SceneGpu,
    frame: &crate::frame::FrameUniform,
    pipelines: &crate::renderer::ScenePipelines,
    screen: Option<&crate::scene_metadata::Geometry>,
) -> Result<(), FrameError> {
    gpu.prepare_celestial(frame)?;
    if let Some(screen) = screen {
        prepare_metadata(gpu, frame, screen)?;
    }
    let colour = screen
        .and_then(|screen| screen.forward.as_ref())
        .map_or(pipelines, |(forward, _)| forward);
    gpu.prepare_forward_geometry(colour, frame)?;
    gpu.prepare_blends(colour, frame)
}

/// Adds the velocity attachment, which the main pass clears to zero and never resolves.
pub(crate) fn declare_velocity(
    opaque: &mut PassDeclaration,
    views: &mut Vec<AttachmentView>,
    velocity: Option<&AttachmentView>,
) -> Result<(), FrameError> {
    if let Some(velocity) = velocity {
        let id = attachment_resource("scene velocity", velocity);
        opaque
            .additional_colors
            .push(attachment(id, velocity, false));
        views.push(velocity.with_resource(id)?);
    }
    Ok(())
}

impl FrameRenderer {
    pub(crate) fn validate_scene_mesh_alpha(
        &self,
        gpu: &crate::draw::SceneGpu,
    ) -> Result<(), FrameError> {
        if self.configured_mesh_alpha == Some(false) && gpu.uses_stock_mesh_alpha() {
            return Err(FrameError::MeshAlphaNotConfigured);
        }
        Ok(())
    }
}

/// Checks the screen-space, water and post settings the scene was uploaded with against the
/// renderer.
fn validate_effects(
    renderer: &mut FrameRenderer,
    gpu: &crate::draw::SceneGpu,
    pipelines: &crate::renderer::ScenePipelines,
) -> Result<(), FrameError> {
    renderer.validate_scene_mesh_alpha(gpu)?;
    renderer.validate_ssao(pipelines, gpu.ssao.as_ref())?;
    renderer.validate_water(&gpu.water)?;
    renderer.validate_ssr(gpu.ssr.as_ref())?;
    renderer.validate_post(gpu.post)
}

/// The stock opaque scene of one frame, prepared for composition with caller features.
///
/// It owns the pipelines it selected for the frame and holds the resident scene exclusively
/// until it is dropped; it holds no borrow of the [`FrameRenderer`] that prepared it. Its
/// [`plan`](Self::plan) is the stock passes and attachments, which a caller extends with its own
/// before encoding, and every read a caller feature declares of the stock outputs is validated
/// by the same checks as the stock passes' own.
///
/// ```ignore
/// let mut stock = prepare_stock_scene(
///     renderer,
///     device,
///     encoder,
///     scene,
///     crate::compositor::ColorDepth { color, depth },
///     frame,
/// )?;
/// let plan = stock.plan();
/// let (mut passes, mut views) = (plan.entries.declared().into_owned(), plan.views.to_vec());
/// let (declaration, uniform) = (stock.declaration(), stock.frame());
/// passes.push(caller_pass);
/// views.push(caller_view);
/// let offscreen = stock.take_offscreen_operations();
/// renderer.encode_frame(
///     device,
///     encoder,
///     PassPlan { passes: &passes, views: &views },
///     offscreen.as_deref(),
///     &mut [
///         BorrowedFeature { declaration, prepared: &mut stock },
///         BorrowedFeature { declaration: caller_declaration, prepared: &mut caller },
///     ],
///     FrameInput { uniform, shadow: None },
/// )?;
/// ```
pub struct StockSceneFeature<'a> {
    pub(super) mesh_alpha: bool,
    feature: SceneFeature<'a>,
    declaration: FeatureDeclaration,
    passes: Vec<PassDeclaration>,
    views: Vec<AttachmentView>,
    offscreen: Option<std::sync::Arc<worldrunner_render_program::offscreen::AdmittedOffscreen>>,
}
impl StockSceneFeature<'_> {
    /// The passes the stock scene draws in, with the formats of its attachments.
    #[must_use]
    pub fn declaration(&self) -> FeatureDeclaration {
        self.declaration.clone()
    }

    /// The stock passes and the attachment views they name, in the frame's authored order. The
    /// attachments of every pass are declared here, so a caller reads a stock output by
    /// declaring a read of the resource a pass here produces.
    #[must_use]
    pub fn plan(&self) -> FramePlan<'_> {
        FramePlan {
            entries: worldrunner_render_post::FrameEntries::Declared(&self.passes),
            views: &self.views,
            requested: &[],
        }
    }

    /// Takes the admitted offscreen work retained during preparation, at most once.
    /// Keep it alive through [`FrameRenderer::encode_frame`], which authors its entries ahead
    /// of stock passes. Use the encoder on which the work was prepared.
    #[must_use]
    pub fn take_offscreen_operations(
        &mut self,
    ) -> Option<std::sync::Arc<worldrunner_render_program::offscreen::AdmittedOffscreen>> {
        self.offscreen.take()
    }

    /// The frame uniform the renderer prepared, with exposure and jitter applied. Pass this to
    /// `encode_frame`; the uniform given to [`prepare_stock_scene`] has neither applied yet.
    #[must_use]
    pub fn frame(&self) -> crate::frame::FrameUniform {
        self.feature.frame
    }
}
const _: () = worldrunner_render_post::assert_send_sync::<StockSceneFeature<'static>>();
impl PreparedFeature for StockSceneFeature<'_> {
    fn prepare(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<(), FrameError> {
        self.feature.prepare(context)
    }
    fn commit(&mut self, context: &mut worldrunner_render_post::PrepareContext<'_>) {
        self.feature.commit(context);
    }
    fn finish_draws(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
        drawn: worldrunner_render_post::DrawRecords,
    ) {
        self.feature.finish_draws(context, drawn);
    }
    fn draw(
        &self,
        context: &worldrunner_render_post::DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        self.feature.draw(context, pass)
    }
}

struct SceneDraw<'a, 'b> {
    gpu: &'a mut crate::draw::SceneGpu,
    pipelines: crate::renderer::ScenePipelines,
    color: &'b AttachmentView,
    depth: &'b AttachmentView,
    frame: crate::frame::FrameUniform,
    screen: Option<crate::scene_metadata::Geometry>,
    velocity: Option<AttachmentView>,
    programs: Option<worldrunner_render_program::runtime::AdmittedPrograms>,
    offscreen: Option<std::sync::Arc<worldrunner_render_program::offscreen::AdmittedOffscreen>>,
    depth_mode: crate::renderer::depth::DepthMode,
    lighting_inputs: crate::draw::deferred::lighting_inputs::LightingInputs,
}

fn declare_scene_passes(
    renderer: &FrameRenderer,
    device: &wgpu::Device,
    scene: &SceneDraw<'_, '_>,
) -> Result<super::stock_plan::Base, FrameError> {
    super::unshadowed(
        renderer,
        device,
        &super::SceneInputs {
            gpu: &*scene.gpu,
            pipelines: &scene.pipelines,
            color: scene.color,
            depth: scene.depth,
            velocity: scene.velocity.as_ref(),
            depth_mode: scene.depth_mode,
        },
    )
}

/// Prepares a resident unshadowed scene as a feature that callers compose with their own.
/// Performs depth and effect validation, retains the player's admitted offscreen work, stages
/// dynamic and terrain uploads, and prepares the stock plan.
/// Checked attachments retain their selected mip, array layer and view format.
///
/// Take the returned feature's offscreen operations and forward them to
/// [`FrameRenderer::encode_frame`]. Preparation retains that work without encoding it;
/// the frame executor runs it ahead of the stock passes.
///
/// The submission and abandonment rules of [`FrameRenderer`] apply. Dynamic uploads are staged
/// into `encoder` now, so the feature must be encoded in that encoder's frame or the frame dropped.
///
/// # Errors
/// As [`FrameEncoding::encode_scene`](super::FrameEncoding::encode_scene).
pub fn prepare_stock_scene<'a>(
    renderer: &mut FrameRenderer,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    scene: PrefixScene<'a>,
    attachments: ColorDepth<'_>,
    frame: crate::frame::FrameUniform,
) -> Result<StockSceneFeature<'a>, FrameError> {
    let draw = prepare_scene_draw(renderer, device, encoder, scene, attachments, &frame)?;
    finish_stock_scene(renderer, device, encoder, draw)
}

/// The scene colour and depth attachments of one frame.
#[derive(Clone, Copy)]
pub struct ColorDepth<'a> {
    pub color: &'a AttachmentView,
    pub depth: &'a AttachmentView,
}

impl ColorDepth<'_> {
    pub(crate) fn samples(self, pipeline_samples: u32) -> u32 {
        pipeline_samples
            .max(self.color.texture().sample_count())
            .max(self.depth.texture().sample_count())
    }
}

fn prepare_scene_draw<'a, 'b>(
    renderer: &mut FrameRenderer,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    scene: PrefixScene<'a>,
    attachments: ColorDepth<'b>,
    frame: &crate::frame::FrameUniform,
) -> Result<SceneDraw<'a, 'b>, FrameError> {
    let PrefixScene { gpu, pipelines } = scene;
    let ColorDepth { color, depth } = attachments;
    renderer.validate_taa_depth(depth)?;
    validate_effects(renderer, gpu, pipelines)?;
    renderer.check_stock_route(gpu, color.size(), attachments.samples(pipelines.samples))?;
    renderer.validate_route_depth(gpu, color.size(), encoder, depth)?;
    if let Some(screen) = &mut renderer.ssao {
        screen.receiver = None;
    }
    renderer.prepare_scene_inputs(device, gpu)?;
    let depth_mode = renderer.forward_depth(gpu, depth);
    let selected = renderer.color_pipelines(pipelines, depth_mode);
    let pipelines = &selected;
    let writes_velocity = renderer.adopt_scene_velocity(gpu, pipelines);
    let velocity = renderer.velocity_attachment(writes_velocity)?;
    let PlayerWork {
        programs,
        offscreen,
    } = encode_player_work(gpu, encoder, renderer, pipelines, velocity.is_some())?;
    gpu.prepare_dynamic(encoder, pipelines)?;
    let frame = renderer.prepare_uniform(*frame)?;
    if !gpu.uses_frame_depth() {
        gpu.select_declared_frame(&frame)?;
        gpu.retain_declared_groups(encoder)?;
        gpu.prepare_gbuffer(
            pipelines,
            &frame,
            crate::renderer::depth::DepthMode::Independent,
        )?;
    }
    gpu.prepare_terrain_geometry(device, encoder, &frame, color.size())?;
    renderer.publish_game_terrain(gpu, &frame, color.size());
    gpu.prepare_sky(device, encoder, &frame)?;
    gpu.prepare_terrain_pages(device, encoder, &frame, color.size())?;
    let screen = renderer.geometry_for_depth(depth_mode);
    prepare_scene_pipelines(gpu, &frame, pipelines, screen.as_ref())?;
    let (occlusion, environment) = renderer.lighting_inputs();
    Ok(SceneDraw {
        gpu,
        pipelines: selected,
        color,
        depth,
        frame,
        screen,
        velocity,
        programs,
        offscreen,
        depth_mode,
        lighting_inputs: crate::draw::deferred::lighting_inputs::LightingInputs {
            shadows: None,
            occlusion,
            environment,
        },
    })
}

fn finish_stock_scene<'a>(
    renderer: &mut FrameRenderer,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    mut draw: SceneDraw<'a, '_>,
) -> Result<StockSceneFeature<'a>, FrameError> {
    let mut plan = declare_scene_passes(renderer, device, &draw)?;
    draw.gpu.hold_celestial(encoder)?;
    let contour = renderer.plan_contours(
        super::ContourEncoding { device, encoder },
        super::ContourScene {
            gpu: draw.gpu,
            pipelines: &draw.pipelines,
        },
        &draw.frame,
        PassPlanMut::new(&mut plan.passes, &mut plan.views),
        &mut plan.declaration,
    )?;
    let offscreen = draw.offscreen.take();
    Ok(StockSceneFeature {
        mesh_alpha: plan.mesh_alpha,
        feature: draw.into_feature(contour),
        declaration: plan.declaration,
        passes: plan.passes,
        views: plan.views,
        offscreen,
    })
}

impl<'a> SceneDraw<'a, '_> {
    fn into_feature(self, contour: Option<crate::draw::ContourDraw>) -> SceneFeature<'a> {
        SceneFeature {
            publications: crate::draw::DrawPublications::default(),
            lighting_inputs: Some(self.lighting_inputs),
            screen: self.screen,
            programs: self.programs,
            contour,
            gpu: self.gpu,
            pipelines: Cow::Owned(self.pipelines),
            frame: self.frame,
            gbuffer_mode: crate::renderer::depth::DepthMode::Independent,
        }
    }
}
