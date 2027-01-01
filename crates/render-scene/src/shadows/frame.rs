use crate::compositor::pass_plan::PassPlanMut;
use crate::compositor::snapshot_capture::ComposedCapture;
use crate::compositor::{ColorDepth, ComposedFrameInput, FrameInput, PassPlan};

use super::{
    BorrowedFeature, CascadeFitting, CasterScene, DirectionalShadowSettings, FrameUniform,
    GpuContext, SceneEffects, SceneGpu, ScenePipelines, SceneView, ShadowError, ShadowMap,
    ShadowedScene, TerrainCasters, TerrainFrame, cascades, lent, light_frame, refresh, resources,
    terrain_caster,
};

#[path = "compaction.rs"]
mod compaction;

struct ShadowFrameResources<'a> {
    gpu: &'a mut SceneGpu,
    pipelines: &'a ScenePipelines,
    object_caster: &'a crate::object::program::Context,
    terrain_caster: &'a terrain_caster::TerrainCaster,
    depth_frames: &'a [(
        worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
        crate::draw::decals::EmptyGroup,
    )],
    effects: &'a SceneEffects,
    settings: DirectionalShadowSettings,
    shadows_enabled: bool,
    /// Player offscreen work the frame admitted, run before its first pass.
    offscreen: Option<std::sync::Arc<worldrunner_render_program::offscreen::AdmittedOffscreen>>,
}

/// The renderer a frame schedules through, and the depth range and fit to cascade by, when
/// the frame is depth-fitted. Empty depth evidence clears all maps and disables receiver
/// sampling; the ordinary frame retains its original schedule.
pub(super) struct FitInput<'a> {
    pub(super) scheduler: &'a mut crate::compositor::FrameRenderer,
    pub(super) fitting: Option<CascadeFitting>,
}

/// What the cascade preparation encodes into and looks through.
struct ShadowWorkContext<'a> {
    context: &'a GpuContext,
    view: &'a SceneView,
    encoder: &'a mut wgpu::CommandEncoder,
}

/// The device context and the encoder the schedule's contour planning records against.
struct ContextEncoder<'a> {
    context: &'a GpuContext,
    encoder: &'a mut wgpu::CommandEncoder,
}

/// The scene state a shadow schedule is completed from.
#[derive(Clone, Copy)]
struct ScheduledScene<'a> {
    gpu: &'a SceneGpu,
    frame: &'a SceneFrame,
}

struct SceneFrame {
    depth_mode: crate::renderer::depth::DepthMode,
    selected: ScenePipelines,
    frame: FrameUniform,
    screen: Option<crate::scene_metadata::Geometry>,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    samples: u32,
}

struct ShadowWork {
    cascades: cascades::CascadeViews,
    refresh: [bool; 4],
}

struct ShadowScheduleWork<'a> {
    shadow: ShadowWork,
    groups: crate::scene_metadata::receiver::SetTwo,
    schedule: crate::compositor::ShadowSchedule,
    contour: Option<crate::draw::ContourDraw>,
    map: &'a ShadowMap,
}

impl ShadowedScene {
    pub(super) fn encode_fitted(
        &mut self,
        context: &GpuContext,
        view: &SceneView,
        attachments: ColorDepth<'_>,
        encoder: &mut wgpu::CommandEncoder,
        input: FitInput<'_>,
    ) -> Result<(), ShadowError> {
        self.refuse_programs()?;
        let FitInput { scheduler, fitting } = input;
        self.validate_fitted_route(scheduler, encoder, attachments)?;
        let offscreen = crate::compositor::offscreen::take_offscreen(&mut self.gpu, encoder)?;
        self.update_caster_pipelines(context);
        let mut replacement = self.replacement_map(context)?;
        let mut next_refresh = self.refresh_for_frame(replacement.is_some());
        let mut resources = ShadowFrameResources {
            gpu: &mut self.gpu,
            pipelines: &self.pipelines,
            object_caster: &self.object_caster,
            terrain_caster: &self.terrain_caster,
            depth_frames: &self.depth_frames,
            effects: &self.effects,
            settings: self.settings,
            shadows_enabled: self.shadows_enabled,
            offscreen,
        };
        let scene =
            resources.prepare_scene_frame(context, view, attachments, encoder, scheduler)?;
        let shadow = resources.prepare_shadow_work(
            ShadowWorkContext {
                context,
                view,
                encoder,
            },
            &scene.frame,
            fitting,
            &mut next_refresh,
            attachments.color.size(),
        )?;
        let map = replacement.as_mut().unwrap_or(&mut self.map);
        map.select_frame_slot(self.frame_slot);
        map.retain(encoder)?;
        let work = shadow.complete_shadow_schedule(
            ContextEncoder { context, encoder },
            attachments,
            scheduler,
            ScheduledScene {
                gpu: &*resources.gpu,
                frame: &scene,
            },
            map,
        )?;
        resources.encode_schedule(context, encoder, scheduler, scene, work)?;
        if let Some(map) = replacement {
            self.map = map;
        }
        next_refresh.publish(encoder, &self.refresh)?;
        Ok(())
    }
}

impl ShadowedScene {
    fn validate_fitted_route(
        &self,
        scheduler: &mut crate::compositor::FrameRenderer,
        encoder: &mut wgpu::CommandEncoder,
        attachments: ColorDepth<'_>,
    ) -> Result<(), ShadowError> {
        scheduler.validate_scene_mesh_alpha(&self.gpu)?;
        scheduler.check_suffix_route(
            &self.gpu,
            encoder,
            attachments.color.size(),
            attachments.samples(self.pipelines.samples),
        )?;
        scheduler.validate_route_depth(
            &self.gpu,
            attachments.color.size(),
            encoder,
            attachments.depth,
        )?;
        Ok(())
    }
}
impl ShadowFrameResources<'_> {
    fn prepare_scene_frame(
        &mut self,
        context: &GpuContext,
        view: &SceneView,
        attachments: ColorDepth<'_>,
        encoder: &mut wgpu::CommandEncoder,
        scheduler: &mut crate::compositor::FrameRenderer,
    ) -> Result<SceneFrame, ShadowError> {
        let ColorDepth { color, depth } = attachments;
        ShadowedScene::validate_scheduler(scheduler, self.pipelines, self.effects)?;
        scheduler.prepare_receiver_gradients(
            context.device(),
            self.gpu,
            self.settings.normal_bias_meters,
        )?;
        scheduler.prepare_scene_inputs(context.device(), self.gpu)?;
        let depth_mode = scheduler.forward_depth(self.gpu, depth);
        let selected = scheduler
            .receiver_pipelines(self.pipelines, depth_mode)
            .for_depth(depth_mode);
        self.gpu.prepare_dynamic(encoder, &selected)?;
        let frame = scheduler.prepare_uniform(FrameUniform::new(view, Some(self.effects))?)?;
        if !self.gpu.uses_frame_depth() {
            self.gpu.select_declared_frame(&frame)?;
            self.gpu.retain_declared_groups(encoder)?;
            self.gpu.prepare_gbuffer(
                &selected,
                &frame,
                crate::renderer::depth::DepthMode::Independent,
            )?;
        }
        self.gpu
            .prepare_frame_geometry(context.device(), encoder, &frame, color.size())?;
        scheduler.publish_game_terrain(self.gpu, &frame, color.size());
        self.gpu
            .track_previous_transforms(selected.writes_velocity());
        let screen = scheduler.geometry_for_depth(depth_mode);
        ShadowedScene::prepare_terrain_passes(
            TerrainCasters {
                gpu: self.gpu,
                caster: self.terrain_caster,
                objects: self.shadows_enabled.then_some(self.object_caster),
            },
            TerrainFrame {
                screen: screen.as_ref(),
                selected: &selected,
                frame: &frame,
            },
        )?;
        Ok(SceneFrame {
            depth_mode,
            selected,
            frame,
            screen,
            color_format: color.format(),
            depth_format: depth.format(),
            samples: color.texture().sample_count(),
        })
    }

    fn prepare_shadow_work(
        &self,
        work_context: ShadowWorkContext<'_>,
        frame: &FrameUniform,
        fitting: Option<CascadeFitting>,
        next_refresh: &mut refresh::RefreshCache,
        size: [u32; 2],
    ) -> Result<ShadowWork, ShadowError> {
        let ShadowWorkContext {
            context,
            view,
            encoder,
        } = work_context;
        let mut cascades = ShadowedScene::prepare_cascades(
            CasterScene {
                gpu: self.gpu,
                effects: self.effects,
                settings: self.settings,
            },
            view,
            frame.shadow_direction,
            fitting,
        )?;
        self.gpu.prepare_caster_terrain(
            context.device(),
            encoder,
            &cascades.matrices,
            self.settings.resolution,
        )?;
        let refresh = next_refresh.prepare(
            self.gpu,
            &mut cascades,
            self.settings,
            frame.shadow_direction,
            size,
            self.shadows_enabled,
        );
        Ok(ShadowWork { cascades, refresh })
    }

    fn encode_schedule(
        &mut self,
        context: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        scheduler: &mut crate::compositor::FrameRenderer,
        scene: SceneFrame,
        work: ShadowScheduleWork<'_>,
    ) -> Result<(), ShadowError> {
        let offscreen = self.offscreen.take();
        let ShadowScheduleWork {
            shadow,
            groups,
            schedule,
            contour,
            map,
        } = work;
        let lend = || {
            lent::lend(
                map,
                &shadow.cascades,
                self.settings,
                self.effects.shadows().sampling(),
            )
        };
        scheduler.publish_game_shadows(lend);
        let (occlusion, environment) = scheduler.lighting_inputs();
        // A frame whose receivers skip their shadows lights the G-buffer without them too.
        let lighting_inputs = crate::draw::deferred::lighting_inputs::LightingInputs {
            shadows: (self.shadows_enabled && self.gpu.has_deferred_lighting())
                .then(lend)
                .flatten(),
            occlusion,
            environment,
        };
        let frame = scene.frame;
        let mut feature =
            self.make_shadow_feature(scene, shadow, &groups, contour, map, lighting_inputs);
        scheduler.encode_authored_frame(
            context.device(),
            encoder,
            ComposedCapture {
                plan: PassPlan {
                    passes: &schedule.passes,
                    views: &schedule.views,
                },
                program: offscreen.as_deref(),
                features: &mut [BorrowedFeature {
                    declaration: schedule.declaration,
                    prepared: &mut feature,
                }],
                input: &ComposedFrameInput {
                    frame: FrameInput {
                        uniform: frame,
                        shadow: Some(&map.group),
                    },
                    mesh_alpha: Some(schedule.mesh_alpha),
                },
            },
        )?;
        Ok(())
    }

    fn make_shadow_feature<'a>(
        &'a mut self,
        scene: SceneFrame,
        shadow: ShadowWork,
        groups: &'a crate::scene_metadata::receiver::SetTwo,
        contour: Option<crate::draw::ContourDraw>,
        map: &'a ShadowMap,
        lighting_inputs: crate::draw::deferred::lighting_inputs::LightingInputs,
    ) -> ShadowFeature<'a> {
        ShadowFeature {
            publications: crate::draw::DrawPublications::default(),
            screen: scene.screen,
            contour,
            gpu: self.gpu,
            pipelines: scene.selected,
            object_caster: self.object_caster,
            terrain_caster: self.terrain_caster,
            depth_frames: self.depth_frames,
            shadow_groups: groups,
            alpha_shadow: &map.group,
            cascades: shadow.cascades,
            refresh: shadow.refresh,
            color_format: scene.color_format,
            depth_format: scene.depth_format,
            samples: scene.samples,
            frame: scene.frame,
            shadow_uniform: &map.uniform,
            settings: self.settings,
            sampling: self.effects.shadows().sampling(),
            lighting_inputs,
            gbuffer_mode: crate::renderer::depth::DepthMode::Independent,
        }
    }
}

impl ShadowWork {
    fn complete_shadow_schedule<'a>(
        self,
        context: ContextEncoder<'_>,
        attachments: ColorDepth<'_>,
        scheduler: &mut crate::compositor::FrameRenderer,
        scene: ScheduledScene<'_>,
        map: &'a ShadowMap,
    ) -> Result<ShadowScheduleWork<'a>, ShadowError> {
        let ContextEncoder { context, encoder } = context;
        let ColorDepth { color, depth } = attachments;
        let ScheduledScene { gpu, frame: scene } = scene;
        let card_depth = scene.selected.card_reject().then_some(depth);
        let groups = map.receiver_groups(scheduler, context.device(), card_depth);
        let mut schedule = crate::compositor::ShadowSchedule::new(
            &map.depth,
            color,
            depth,
            &scene.selected,
            self.refresh,
            scheduler,
        )?;
        schedule.complete(
            scheduler,
            crate::compositor::ScheduleCompletion {
                gpu,
                selected: &scene.selected,
                device: context.device(),
                size: color.size(),
                depth_mode: scene.depth_mode,
                card_reject: card_depth.is_some(),
                encoder: &*encoder,
            },
        )?;
        gpu.hold_celestial(encoder)?;
        let contour = scheduler.plan_contours(
            crate::compositor::ContourEncoding {
                device: context.device(),
                encoder,
            },
            crate::compositor::ContourScene {
                gpu,
                pipelines: &scene.selected,
            },
            &scene.frame,
            PassPlanMut::new(&mut schedule.passes, &mut schedule.views),
            &mut schedule.declaration,
        )?;
        Ok(ShadowScheduleWork {
            shadow: self,
            groups,
            schedule,
            contour,
            map,
        })
    }
}

struct ShadowFeature<'a> {
    publications: crate::draw::DrawPublications,
    screen: Option<crate::scene_metadata::Geometry>,
    contour: Option<crate::draw::ContourDraw>,
    gpu: &'a mut SceneGpu,
    pipelines: ScenePipelines,
    object_caster: &'a crate::object::program::Context,
    terrain_caster: &'a terrain_caster::TerrainCaster,
    depth_frames: &'a [(
        worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
        crate::draw::decals::EmptyGroup,
    )],
    shadow_groups: &'a crate::scene_metadata::receiver::SetTwo,
    alpha_shadow: &'a wgpu::BindGroup,
    cascades: cascades::CascadeViews,
    refresh: [bool; 4],
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    samples: u32,
    frame: FrameUniform,
    shadow_uniform: &'a wgpu::Buffer,
    settings: DirectionalShadowSettings,
    sampling: worldrunner_render_plan::SceneShadowSampling,
    lighting_inputs: crate::draw::deferred::lighting_inputs::LightingInputs,
    gbuffer_mode: crate::renderer::depth::DepthMode,
}

const _: () = worldrunner_render_post::assert_send_sync::<ShadowFeature<'static>>();
impl worldrunner_render_post::PreparedFeature for ShadowFeature<'_> {
    fn prepare(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        self.gpu.refuse_multisampled_route(self.samples)?;
        self.gbuffer_mode =
            self.gpu
                .prepare_frame_gbuffer(&self.pipelines, context, &self.frame)?;
        if self.gpu.has_deferred_lighting() {
            self.gpu
                .prepare_deferred_lighting(
                    &self.pipelines,
                    (self.color_format, self.depth_format, self.samples),
                    &self.lighting_inputs,
                    context,
                )
                .map_err(
                    |error| worldrunner_render_post::FrameError::FeaturePreparation {
                        feature: "deferred lighting",
                        reason: error.to_string(),
                    },
                )?;
        }
        self.gpu
            .prepare_borrowed_instances(context)
            .map_err(worldrunner_render_post::FrameError::Memory)?;
        Ok(())
    }

    fn commit(&mut self, context: &mut worldrunner_render_post::PrepareContext<'_>) {
        self.publications.install(
            context,
            crate::draw::PassInstallation::Installed,
            self.screen.is_some(),
            self.gpu.ssao,
        );
        self.gpu.reset_pass_statistics(
            &mut context.publications(),
            self.publications.earlier_passes(),
        );
        self.gpu.commit_borrowed_instances(context);
        self.gpu.commit_frame(context, self.frame);
        self.select_views(context);
        self.gpu.prepare_view_compaction(context, None, &self.frame);
        self.prepare_cascade_compaction(context);
        for (index, &matrix) in self.cascades.matrices.iter().enumerate() {
            let light_frame = light_frame(&self.frame, matrix);
            context.upload_buffer(&self.depth_frames[index].0, 0, &light_frame.to_bytes());
        }
        context.upload_buffer(
            self.shadow_uniform,
            0,
            &resources::uniform_bytes_with_sampling(&self.cascades, self.settings, self.sampling),
        );
    }

    fn finish_draws(
        &mut self,
        context: &mut worldrunner_render_post::PrepareContext<'_>,
        drawn: worldrunner_render_post::DrawRecords,
    ) {
        let mut frame = context.publications();
        for (_, drawn) in drawn.into_typed::<crate::draw::SceneDrawn>() {
            self.publications.stage(&mut frame, self.gpu, drawn);
        }
        self.publications.publish(context, self.gpu);
    }

    fn draw(
        &self,
        context: &worldrunner_render_post::DrawContext,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> worldrunner_render_post::DrawRecord {
        if context.slot == worldrunner_render_post::PassSlot::ContourIds {
            return self
                .gpu
                .draw_contours(pass, self.contour.as_ref().expect("declared contour pass"))
                .into();
        }
        if context.slot == worldrunner_render_post::PassSlot::Celestial {
            self.gpu.draw_celestial(pass);
            return worldrunner_render_post::DrawRecord::none();
        }
        #[cfg(test)]
        crate::scene_metadata::record_pass(context.slot);
        if context.slot == worldrunner_render_post::PassSlot::DeferredGbuffer {
            return self
                .gpu
                .record_gbuffer(pass, &self.pipelines, self.gbuffer_mode);
        }
        if context.slot == worldrunner_render_post::PassSlot::DeferredLighting {
            return self.gpu.draw_deferred_lighting(pass).into();
        }
        let drawn = match context.slot {
            worldrunner_render_post::PassSlot::DepthNormalPrepass => {
                match self.draw_prepass(pass) {
                    Ok(drawn) => drawn,
                    Err(error) => return worldrunner_render_post::DrawRecord::failed(error),
                }
            }
            worldrunner_render_post::PassSlot::ShadowCasters(index) => {
                let Some(drawn) = (match self.draw_casters(pass, index) {
                    Ok(drawn) => drawn,
                    Err(error) => return worldrunner_render_post::DrawRecord::failed(error),
                }) else {
                    return worldrunner_render_post::DrawRecord::none();
                };
                drawn
            }
            worldrunner_render_post::PassSlot::TransparentAlpha => {
                pass.set_bind_group(2, self.alpha_shadow, &[]);
                if self.pipelines.alpha_uses_environment() {
                    let (_, group) = self
                        .screen
                        .as_ref()
                        .and_then(|screen| screen.forward.as_ref())
                        .expect("reflection environment");
                    pass.set_bind_group(3, group, &[]);
                }
                crate::draw::SceneDrawn::Blends {
                    light_statistics: self.gpu.draw_blends(pass, &self.pipelines),
                }
            }
            _ => match self.draw_color(pass) {
                Ok(drawn) => drawn,
                Err(error) => return worldrunner_render_post::DrawRecord::failed(error),
            },
        };
        worldrunner_render_post::DrawRecord::new(drawn)
    }
}

impl ShadowFeature<'_> {
    fn draw_prepass(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<crate::draw::SceneDrawn, worldrunner_render_post::FrameError> {
        let screen = self.screen.as_ref().expect("declared prepass");
        self.gpu
            .draw_prepass(pass, screen.prepass_pipelines(), &screen.group)
            .map(crate::draw::SceneDrawn::Prepass)
    }

    fn draw_casters(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        index: u32,
    ) -> Result<Option<crate::draw::SceneDrawn>, worldrunner_render_post::FrameError> {
        if self.cascades.no_receivers {
            return Ok(None);
        }
        let matrix = self.cascades.matrices[index as usize];
        let group = &self.depth_frames[index as usize].1.group;
        let drawn = self.gpu.draw_casters_prepared(
            pass,
            group,
            self.object_caster,
            crate::draw::ShadowCascade { index, matrix },
        )?;
        let caster = self
            .terrain_caster
            .pipeline()
            .expect("the terrain caster is prepared before its passes");
        let terrain = self.gpu.draw_terrain_depth(
            pass,
            &caster,
            group,
            crate::draw::ShadowCascade { index, matrix },
        );
        Ok(Some(crate::draw::SceneDrawn::Casters {
            index,
            drawn,
            terrain,
        }))
    }

    fn bind_receivers(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(screen) = &self.screen {
            pass.set_bind_group(
                3,
                screen
                    .forward
                    .as_ref()
                    .map_or(&screen.ambient, |(_, group)| group),
                &[],
            );
        }
        pass.set_bind_group(2, &self.shadow_groups.object, &[]);
    }

    fn draw_color(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<crate::draw::SceneDrawn, worldrunner_render_post::FrameError> {
        self.bind_receivers(pass);
        self.gpu
            .draw_shadowed(pass, &self.pipelines, &self.shadow_groups.terrain)
            .map(|drawn| self.gpu.colour_drawn(drawn))
    }
}
