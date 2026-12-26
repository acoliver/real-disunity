use super::FrameRenderer;
use super::pass_plan::PassPlan;
use std::borrow::Cow;
use worldrunner_render_post::AttachmentView;
use worldrunner_render_post::BorrowedFeature;
use worldrunner_render_post::FeatureDeclaration;
use worldrunner_render_post::FrameEntries;
use worldrunner_render_post::FrameError;
use worldrunner_render_post::FramePlan;
use worldrunner_render_post::GamePlace;
use worldrunner_render_post::PassDeclaration;
use worldrunner_render_post::PassEntry;
use worldrunner_render_post::PassSlot;

/// A frame's pass list and the views it attaches, owned.
pub(super) struct ListedPlan {
    passes: Vec<PassDeclaration>,
    views: Vec<AttachmentView>,
}

impl ListedPlan {
    pub(super) fn as_plan(&self) -> PassPlan<'_> {
        PassPlan {
            passes: &self.passes,
            views: &self.views,
        }
    }
}

/// The scene a frame is drawn from: its resident GPU state and the pipelines its draws select
/// from. A depth prefix draws its suffix with them.
pub struct PrefixScene<'a> {
    pub gpu: &'a mut crate::draw::SceneGpu,
    pub pipelines: &'a crate::renderer::ScenePipelines,
}

/// What a caller adds to a depth prefix: the passes, views, requested effects and operations of
/// `plan`, and the `features` that prepare them.
pub struct PrefixContribution<'a, 'p> {
    pub plan: &'a FramePlan<'p>,
    pub features: &'a mut [BorrowedFeature<'p>],
}

fn reborrow_features<'a>(features: &'a mut [BorrowedFeature<'_>]) -> Vec<BorrowedFeature<'a>> {
    features
        .iter_mut()
        .map(|feature| BorrowedFeature {
            declaration: feature.declaration.clone(),
            prepared: &mut *feature.prepared,
        })
        .collect()
}

/// The depth and normal prepass and the first depth level of a frame with screen-space
/// metadata, ready to encode ahead of the rest of the frame.
///
/// [`plan`](Self::plan) is exactly what the prefix completes: the prepass entry
/// (`PassEntry::new(PassSlot::DepthNormalPrepass)`) and the first depth level
/// (`PassEntry::new(PassSlot::DepthPyramid(0))`), both occurrence 0, with the views they attach.
/// The prepass depth attachment holds the device depth the frame's opaque pass reuses. A caller
/// feature that reads one of the prefix's products declares that resource in a later entry and
/// finds the view through `PrepareContext::resource`.
///
/// The suffix frame decides which prefix entries count as completed. Each prefix entry the
/// suffix also lists counts as completed when it has the same colour, extra colour and depth
/// attachments and every one binds the same texture; otherwise the frame is refused with
/// `FrameError::AttachmentContract` or `FrameError::AttachmentView` naming it. A prefix entry
/// the suffix does not list is skipped, not refused, so a suffix that reads only the depth need
/// not repeat the metadata entries.
///
/// The prefix keeps no borrow of the renderer or the scene. It holds the metadata, the target
/// views and the velocity choice the renderer had when it was made, and is for
/// one frame: after a change of effects, targets or size, make a new one with
/// [`FrameRenderer::stock_depth_prefix`].
#[derive(Debug)]
pub struct StockDepthPrefix {
    source: crate::scene_metadata::SceneMetadata,
    material: Option<wgpu::Texture>,
    schedule: super::stock_plan::LogicalPrefix,
    views: Vec<AttachmentView>,
    geometry: FeatureDeclaration,
    depth_mode: crate::renderer::depth::DepthMode,
}
/// The schedule of a prefix and the views its attachments select.
struct PrefixParts {
    schedule: super::stock_plan::LogicalPrefix,
    views: Vec<AttachmentView>,
}

struct PrefixWork<'a, 'b, 'p> {
    prefix: &'a StockDepthPrefix,
    contribution: Option<PrefixContribution<'b, 'p>>,
}

fn prepare_prefix_scene(
    gpu: &mut crate::draw::SceneGpu,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    pipelines: &crate::renderer::ScenePipelines,
    frame: &crate::frame::FrameUniform,
    prefix: &StockDepthPrefix,
) -> Result<(), FrameError> {
    gpu.prepare_dynamic(encoder, pipelines)?;
    if !gpu.uses_frame_depth() {
        // Private route targets are prepared before prefix game passes can write them.
        gpu.prepare_route_targets(device, prefix.source.size)?;
    }
    // Prefix features read terrain chunks and resident textures that the suffix also lends.
    // Select terrain once at metadata size so a mismatched suffix fails before publishing.
    gpu.prepare_terrain_geometry(device, encoder, frame, prefix.source.size)?;
    Ok(())
}

fn prefix_depth(
    relief: bool,
    source: &crate::scene_metadata::SceneMetadata,
) -> crate::renderer::depth::DepthMode {
    use crate::renderer::depth::DepthMode;
    if !source.depth.format().has_stencil_aspect() {
        DepthMode::Independent
    } else if relief && source.receiver.is_none() {
        DepthMode::Shared
    } else {
        DepthMode::Reuse
    }
}

impl StockDepthPrefix {
    fn new(
        renderer: &FrameRenderer,
        source: crate::scene_metadata::SceneMetadata,
        relief: bool,
    ) -> Result<Self, FrameError> {
        let (schedule, views) = renderer.derive_prefix(&source)?;
        let plan = PrefixParts { schedule, views };
        Ok(Self::from_plan(renderer, source, relief, plan))
    }

    fn from_plan(
        renderer: &FrameRenderer,
        source: crate::scene_metadata::SceneMetadata,
        relief: bool,
        plan: PrefixParts,
    ) -> Self {
        let PrefixParts { schedule, views } = plan;
        let geometry = FeatureDeclaration {
            passes: vec![schedule.prepass.clone()],
            effects: vec![],
        };
        let depth_mode = prefix_depth(relief, &source);
        let material = renderer
            .ssr
            .as_ref()
            .map(|ssr| ssr.material_target().clone());
        Self {
            source,
            material,
            schedule,
            views,
            geometry,
            depth_mode,
        }
    }

    fn with_route(
        mut self,
        device: &wgpu::Device,
        gpu: &crate::draw::SceneGpu,
    ) -> Result<Self, FrameError> {
        if gpu.uses_frame_depth() {
            gpu.plan_prefix_gbuffer(
                device,
                self.source.size,
                &mut self.schedule.passes,
                &mut self.views,
                &mut self.geometry,
            )?;
            super::forward_order::forward_order(&mut self.schedule.passes);
        }
        Ok(self)
    }

    /// The prefix passes and the views they attach. Clone them to build the suffix plan.
    #[must_use]
    pub fn plan(&self) -> FramePlan<'_> {
        FramePlan {
            entries: FrameEntries::Declared(&self.schedule.passes),
            views: &self.views,
            requested: &[],
        }
    }

    /// Encodes the prefix with `contribution`'s passes, views, requested effects, operations
    /// and features included before the whole is validated. The contribution is checked like
    /// any other frame input: it may not repeat an entry, and a read it declares needs an earlier
    /// producer in the combined list. A prefix accepts only declared entries.
    ///
    /// Submission and abandonment follow [`FrameRenderer`]: the prefix is complete only in
    /// the frame of `encoder`, and the suffix must encode in that frame.
    ///
    /// # Errors
    /// `FrameError::UnsupportedEffect("native work in a geometry prefix")` for mixed entries,
    /// or preparation and validation errors as in [`FrameRenderer::encode_frame`].
    pub fn encode(
        &self,
        renderer: &mut FrameRenderer,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: PrefixScene<'_>,
        frame: crate::frame::FrameUniform,
        contribution: PrefixContribution<'_, '_>,
    ) -> Result<(), FrameError> {
        let frame = self.checked_uniform(renderer, scene.gpu, &frame)?;
        renderer.encode_prefix(
            device,
            encoder,
            scene,
            &frame,
            PrefixWork {
                prefix: self,
                contribution: Some(contribution),
            },
        )
    }

    fn checked_uniform(
        &self,
        renderer: &FrameRenderer,
        gpu: &crate::draw::SceneGpu,
        frame: &crate::frame::FrameUniform,
    ) -> Result<crate::frame::FrameUniform, FrameError> {
        let lists_gbuffer = self
            .schedule
            .passes
            .iter()
            .any(|pass| pass.slot == PassSlot::DeferredGbuffer);
        if gpu.uses_frame_depth() != lists_gbuffer {
            return Err(FrameError::MissingPass(PassEntry::new(
                PassSlot::DeferredGbuffer,
            )));
        }
        gpu.check_route_options()?;
        if gpu.uses_frame_depth() {
            let current = renderer
                .ssao
                .as_ref()
                .ok_or(FrameError::MissingPass(PassEntry::new(
                    PassSlot::DepthNormalPrepass,
                )))?;
            let current = crate::draw::GbufferFrame::from_metadata(self.source.size, current)?;
            if current.depth.as_ref().map(AttachmentView::texture)
                != crate::draw::GbufferFrame::from_metadata(self.source.size, &self.source)?
                    .depth
                    .as_ref()
                    .map(AttachmentView::texture)
            {
                return Err(FrameError::AttachmentView(
                    crate::frame::metadata::FrameProduct::prepass_depth().resource(),
                ));
            }
            if let Some(gbuffer) = self
                .schedule
                .passes
                .iter()
                .find(|pass| pass.slot == PassSlot::DeferredGbuffer)
            {
                for attachment in gbuffer.color.iter().chain(&gbuffer.additional_colors) {
                    let planned = self
                        .views
                        .iter()
                        .find(|view| view.resource() == attachment.resource);
                    let current = gpu.route_view(attachment.resource.name);
                    if planned
                        .zip(current.as_ref())
                        .is_none_or(|(planned, current)| planned.texture() != current.texture())
                    {
                        return Err(FrameError::AttachmentView(attachment.resource));
                    }
                }
            }
        }
        renderer.prepare_uniform(*frame)
    }
}

impl FrameRenderer {
    pub(crate) fn gbuffer_frame(
        &self,
        gpu: &crate::draw::SceneGpu,
        size: [u32; 2],
        encoder: Option<&wgpu::CommandEncoder>,
    ) -> Result<crate::draw::GbufferFrame, FrameError> {
        if !gpu.uses_frame_depth() {
            return Ok(crate::draw::GbufferFrame { size, depth: None });
        }
        if let Some(source) = &self.ssao {
            return crate::draw::GbufferFrame::from_metadata(size, source);
        }
        let Some(encoder) = encoder else {
            return Err(FrameError::MissingPass(PassEntry::new(
                PassSlot::DepthNormalPrepass,
            )));
        };
        let prefix = self
            .chain
            .geometry_prefix_plan(encoder)?
            .ok_or(FrameError::MissingPass(PassEntry::new(
                PassSlot::DepthNormalPrepass,
            )))?;
        crate::draw::GbufferFrame::from_passes(size, &prefix.entries.declared(), prefix.views)
    }
}

fn extend_prepass_views(
    prepass: &PassDeclaration,
    prefix_views: &[AttachmentView],
    views: &mut Vec<AttachmentView>,
    shared_route: bool,
) -> Result<(), FrameError> {
    for attachment in prepass
        .color
        .iter()
        .chain(&prepass.additional_colors)
        .chain(&prepass.depth)
    {
        let prefix_view = prefix_views
            .iter()
            .find(|view| view.resource() == attachment.resource)
            .ok_or(FrameError::AttachmentView(attachment.resource))?;
        if let Some(existing) = views
            .iter()
            .find(|view| view.resource() == attachment.resource)
        {
            if shared_route && existing.texture() != prefix_view.texture() {
                return Err(FrameError::AttachmentView(attachment.resource));
            }
        } else {
            views.push(prefix_view.clone());
        }
    }
    Ok(())
}

impl FrameRenderer {
    /// The write keys of `textures` in this renderer's capture registry, for a capture's write
    /// contract.
    ///
    /// # Errors
    /// [`FrameError`] when the renderer's registry refuses a texture.
    pub fn capture_texture_keys(
        &mut self,
        textures: &[&wgpu::Texture],
    ) -> Result<Vec<worldrunner_render_gpu::submission::capture::WriteKey>, FrameError> {
        self.chain
            .capture_write_keys(textures)
            .map_err(FrameError::from)
    }
    pub(crate) fn clear_capture_resources(&mut self) {
        self.chain.clear_capture_resources();
    }

    /// The stock depth prefix of the frame `scene` is drawn in. It prepares the renderer's inputs
    /// from the scene first, as [`prepare_stock_scene`](super::prepare_stock_scene) does, takes
    /// the same decision on whether the colour draws write velocity, then plans the prefix from
    /// the screen-space metadata the renderer holds and from whether the scene draws relief. `pipelines` are the ones the suffix draws with.
    ///
    /// # Errors
    /// `FrameError::UnsupportedEffect("stock depth prefix needs screen-space metadata")` when the
    /// renderer has none: no SSAO, reflections or depth fitting were configured. A blended
    /// mesh on a configured renderer without the mesh-alpha capability returns
    /// [`FrameError::MeshAlphaNotConfigured`].
    pub fn stock_depth_prefix(
        &mut self,
        device: &wgpu::Device,
        scene: PrefixScene<'_>,
    ) -> Result<StockDepthPrefix, FrameError> {
        let PrefixScene { gpu, pipelines } = scene;
        self.validate_scene_mesh_alpha(gpu)?;
        self.check_stock_route(gpu, self.targets().config().size, pipelines.samples)?;
        if self.ssao.is_none() {
            return Err(FrameError::UnsupportedEffect(
                "stock depth prefix needs screen-space metadata",
            ));
        }
        self.prepare_scene_inputs(device, gpu)?;
        self.adopt_scene_velocity(gpu, pipelines);
        let source = self.ssao.as_ref().expect("metadata checked").clone();
        StockDepthPrefix::new(self, source, gpu.has_relief())?.with_route(device, gpu)
    }

    pub(crate) fn encode_depth_prefix(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: PrefixScene<'_>,
        frame: &crate::frame::FrameUniform,
        source: &crate::scene_metadata::SceneMetadata,
    ) -> Result<(), FrameError> {
        let plan = self.plan_prefix(source, frame)?;
        let prefix = StockDepthPrefix::from_plan(
            self,
            source.clone(),
            scene.gpu.has_relief(),
            PrefixParts {
                schedule: (*plan.schedule).clone(),
                views: (*plan.views).clone(),
            },
        )
        .with_route(device, scene.gpu)?;
        self.encode_prefix(
            device,
            encoder,
            scene,
            frame,
            PrefixWork {
                prefix: &prefix,
                contribution: None,
            },
        )
    }

    fn encode_prefix(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: PrefixScene<'_>,
        frame: &crate::frame::FrameUniform,
        work: PrefixWork<'_, '_, '_>,
    ) -> Result<(), FrameError> {
        let PrefixWork { prefix, .. } = &work;
        prepare_prefix_scene(scene.gpu, device, encoder, scene.pipelines, frame, prefix)?;
        self.encode_prefix_features(device, encoder, scene, frame, work)
    }

    fn prefix_contribution<'b, 'p>(
        contribution: Option<PrefixContribution<'b, 'p>>,
        passes: &mut Vec<PassDeclaration>,
        views: &mut Vec<AttachmentView>,
        requested: &mut Vec<&'static str>,
    ) -> Result<Option<&'b mut [BorrowedFeature<'p>]>, FrameError> {
        let Some(PrefixContribution { plan, features }) = contribution else {
            return Ok(None);
        };
        let FrameEntries::Declared(declared) = plan.entries else {
            return Err(FrameError::UnsupportedEffect(
                "native work in a geometry prefix",
            ));
        };
        passes.extend_from_slice(declared);
        views.extend_from_slice(plan.views);
        requested.extend_from_slice(plan.requested);
        Ok(Some(features))
    }

    fn encode_prefix_features(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: PrefixScene<'_>,
        frame: &crate::frame::FrameUniform,
        work: PrefixWork<'_, '_, '_>,
    ) -> Result<(), FrameError> {
        let PrefixWork {
            prefix,
            contribution,
        } = work;
        let PrefixScene { gpu, pipelines } = scene;
        // Publish resident textures and meshes here because prefix game passes may sample them.
        self.publish_game_terrain(gpu, frame, prefix.source.size);
        gpu.prepare_depth_prefix_pages(device, encoder, frame, prefix.source.size)?;
        let mut passes = prefix.schedule.passes.clone();
        let mut views = prefix.views.clone();
        let mut requested = Vec::new();
        self.plan_game_prefix(frame, &mut passes, &mut views)?;
        let extra =
            Self::prefix_contribution(contribution, &mut passes, &mut views, &mut requested)?;
        let mut geometry = match Self::prefix_geometry(gpu, pipelines, frame, prefix) {
            Ok(geometry) => geometry,
            Err(error) => {
                self.chain.discard_prefix_plan();
                return Err(error);
            }
        };
        let mut screen = crate::ssao::passes::ScreenFeature {
            ssao: &prefix.source,
            material: prefix.material.as_ref(),
            frame: *frame,
        };
        let mut features = vec![
            BorrowedFeature {
                declaration: prefix.geometry.clone(),
                prepared: &mut geometry,
            },
            BorrowedFeature {
                declaration: prefix.schedule.screen.clone(),
                prepared: &mut screen,
            },
        ];
        if let Some(extra) = extra {
            features.extend(reborrow_features(extra));
        }
        self.encode_prefix_plan(
            device,
            encoder,
            &FramePlan {
                entries: FrameEntries::Declared(&passes),
                views: &views,
                requested: &requested,
            },
            &mut features,
        )?;
        self.record_game_work(encoder)
    }

    /// Plans the game's passes after the depth prepass into the prefix, immediately after the
    /// prepass and before the depth levels that read it, with the camera of the frame the prefix
    /// belongs to, and with the loads the frame that completes the prefix plans them with. A
    /// renderer whose game has no depth-prefix feature plans nothing.
    ///
    /// # Errors
    /// [`FrameError`] when a depth-prefix feature refuses to plan, and
    /// [`FrameError::MissingPass`] naming the depth prepass when it planned passes into a prefix
    /// that has none. A refused prefix keeps no plan for the next one.
    pub(super) fn plan_game_prefix(
        &mut self,
        frame: &crate::frame::FrameUniform,
        passes: &mut Vec<worldrunner_render_post::PassDeclaration>,
        views: &mut Vec<AttachmentView>,
    ) -> Result<(), FrameError> {
        if !self.chain.has_prefix_features() {
            return Ok(());
        }
        self.game_camera.set(&super::FrameCamera::of(
            frame,
            self.frame_slot,
            self.selected_time,
        ));
        let stock = passes.len();
        self.chain.plan_prefix_features(passes, views)?;
        super::game::place_after_prepass(passes, stock)
            .inspect_err(|_| self.chain.discard_prefix_plan())
    }

    /// The caller's passes and views for the rest of a frame whose depth prefix, encoded
    /// separately in `encoder`'s frame, ran game passes after the prepass while the frame's own
    /// plan has no prepass (a renderer without screen-space metadata, whose prefix is the depth
    /// fitting's): `plan` with the prefix's prepass and the views it attaches. The game's passes
    /// after the prepass then plan in the frame as they planned in the prefix, so the frame lists
    /// them as completed and its later passes load what they wrote, as in a frame that plans the
    /// prepass itself. `None` leaves `plan` as it is.
    ///
    /// # Errors
    /// [`FrameError`] when `encoder` is not a checked transaction encoder, and
    /// [`FrameError::MissingPass`] naming the depth prepass when the prefix ran game passes without
    /// one.
    pub(super) fn with_prefix_prepass(
        &self,
        encoder: &wgpu::CommandEncoder,
        plan: PassPlan<'_>,
    ) -> Result<Option<ListedPlan>, FrameError> {
        let PassPlan { passes, views } = plan;
        let lists = |passes: &[PassDeclaration], slot| passes.iter().any(|pass| pass.slot == slot);
        if self.ssao.is_some() || lists(passes, PassSlot::DepthNormalPrepass) {
            return Ok(None);
        }
        let Some(prefix) = self.chain.geometry_prefix_plan(encoder)? else {
            return Ok(None);
        };
        let declarations = prefix.entries.declared();
        if !lists(&declarations, PassSlot::Game(GamePlace::AfterDepthPrepass))
            && !lists(
                &declarations,
                PassSlot::Game(GamePlace::AfterDeferredGbuffer),
            )
            && !lists(&declarations, PassSlot::DeferredGbuffer)
        {
            return Ok(None);
        }
        let prepass = declarations
            .iter()
            .find(|pass| pass.slot == PassSlot::DepthNormalPrepass)
            .ok_or(FrameError::MissingPass(PassEntry::new(
                PassSlot::DepthNormalPrepass,
            )))?;
        let shared_route = lists(&declarations, PassSlot::DeferredGbuffer);
        let mut views = views.to_vec();
        extend_prepass_views(prepass, prefix.views, &mut views, shared_route)?;
        let mut passes = passes.to_vec();
        passes.push(prepass.clone());
        Ok(Some(ListedPlan { passes, views }))
    }

    fn encode_prefix_plan(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        plan: &FramePlan<'_>,
        features: &mut [BorrowedFeature<'_>],
    ) -> Result<(), FrameError> {
        #[cfg(test)]
        super::plan_trace::record(true, &plan.entries.declared(), features);
        self.chain
            .encode_geometry_prefix(device, encoder, plan, features)
    }

    fn prefix_geometry<'a>(
        gpu: &'a mut crate::draw::SceneGpu,
        pipelines: &'a crate::renderer::ScenePipelines,
        frame: &crate::frame::FrameUniform,
        prefix: &StockDepthPrefix,
    ) -> Result<super::SceneFeature<'a>, FrameError> {
        let screen = prefix.source.geometry_for_depth(prefix.depth_mode);
        super::scene::prepare_metadata(gpu, frame, &screen)?;
        Ok(super::SceneFeature {
            publications: crate::draw::DrawPublications::default(),
            lighting_inputs: None,
            gpu,
            pipelines: Cow::Borrowed(pipelines),
            frame: *frame,
            screen: Some(screen),
            programs: None,
            contour: None,
            gbuffer_mode: crate::renderer::depth::DepthMode::Independent,
        })
    }

    /// The writes of the screen-space, snapshot and game targets a frame's suffix produces, for a
    /// capture's write contract without stock mesh alpha. Use
    /// [`Self::capture_effect_keys_for_scene`] when composing a stock scene. This allocates the
    /// opaque snapshots a water, reflection or overlay frame needs. A game's persistent targets
    /// are imported at the initial version the frame
    /// imports them at, which is why every capture lists them here, with the publications of
    /// [`Self::capture_write_keys`], rather than as stock textures.
    ///
    /// # Errors
    /// As [`Self::capture_texture_keys`].
    pub fn capture_effect_keys(
        &mut self,
        device: &wgpu::Device,
    ) -> Result<Vec<worldrunner_render_gpu::submission::capture::WriteKey>, FrameError> {
        let request = self.capture_fallback_request()?;
        self.capture_effect_keys_for_suffix(device, request)
    }

    /// The effect writes of a stock scene suffix, including the pre-alpha reflection depth
    /// snapshot when needed. Call before beginning the capture, using the same resident scene
    /// as the suffix.
    ///
    /// # Errors
    /// As [`Self::capture_effect_keys`], or [`FrameError::MeshAlphaNotConfigured`] for a
    /// blended scene without the configured capability.
    pub fn capture_effect_keys_for_scene(
        &mut self,
        device: &wgpu::Device,
        scene: &crate::draw::SceneGpu,
    ) -> Result<Vec<worldrunner_render_gpu::submission::capture::WriteKey>, FrameError> {
        scene.check_route_options()?;
        let request = self.capture_scene_request(scene)?.total;
        self.capture_effect_keys_for_suffix(device, request)
    }

    fn capture_read_request(&self) -> Result<crate::water::planning::SnapshotRequest, FrameError> {
        Ok(self.capture_request()?.total)
    }

    fn capture_fallback_request(
        &self,
    ) -> Result<crate::water::planning::SnapshotRequest, FrameError> {
        let mut submitted = self.snapshot_ready.read().iter().copied().fold(
            crate::water::planning::SnapshotRequest::default(),
            crate::water::planning::SnapshotRequest::union,
        );
        submitted.depths.before_alpha = false;
        Ok(self.capture_read_request()?.union(submitted))
    }

    pub(crate) fn capture_effect_keys_for_suffix(
        &mut self,
        device: &wgpu::Device,
        request: crate::water::planning::SnapshotRequest,
    ) -> Result<Vec<worldrunner_render_gpu::submission::capture::WriteKey>, FrameError> {
        if request.any() {
            let config = self.targets().config();
            request.ensure_depths(
                &mut self.snapshots.get_or_insert_with(|| {
                    std::array::from_fn(|_| crate::water::snapshots::Snapshots::new(device, config))
                })[self.frame_slot],
                device,
                config,
            );
        }
        let velocity = self.targets().velocity_texture().cloned();
        let mut textures = Vec::new();
        textures.extend(velocity.as_ref());
        if let Some(screen) = &self.ssao {
            textures.extend(screen.passes.textures());
            textures.extend([&screen.depth, &screen.normals]);
            if let Some(receiver) = &screen.receiver {
                textures.extend(receiver.textures.iter());
            }
        }
        if let Some(water) = self.game.replaces.stock_water(self.water.as_ref()) {
            textures.extend(water.receivers()[self.frame_slot].iter());
        }
        if let Some(ssr) = &self.ssr {
            textures.extend(ssr.textures());
        }
        if let Some(snapshot) = self.snapshots.as_ref().map(|banks| &banks[self.frame_slot]) {
            textures.extend(snapshot.requested_textures(request)?);
        }
        let game = self.game_capture_imports();
        let imports: Vec<_> = textures
            .into_iter()
            .map(|texture| (texture, None))
            .chain(game.iter().map(|(texture, initial)| (texture, *initial)))
            .collect();
        self.chain
            .capture_write_keys_initial(&imports)
            .map_err(FrameError::from)
    }

    pub fn capture_write_keys(&self) -> Vec<worldrunner_render_gpu::submission::capture::WriteKey> {
        let mut keys = vec![
            super::publication::key(&self.snapshot_ready),
            super::publication::key(&self.post_time),
            super::publication::key(&self.exposure_reset),
            super::publication::key(&self.temporal),
            super::publication::key(&self.contours.published),
        ];
        keys.extend(self.game_capture_publications());
        keys
    }
}
