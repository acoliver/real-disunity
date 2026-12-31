#[cfg(test)]
pub(crate) mod preparation_tests;

#[cfg(test)]
mod capture_pool_tests;
#[cfg(test)]
mod history_planning_tests;

#[cfg(test)]
mod recipe_planning_tests;

#[cfg(test)]
mod planning_tests;

#[cfg(test)]
mod budget_tests;

#[cfg(test)]
mod contour_tests;

#[cfg(test)]
mod targets_tests;

#[cfg(test)]
mod capture_budget_tests;

#[cfg(test)]
pub(crate) mod game_tests;

#[cfg(test)]
pub(crate) mod fixtures;

use crate::ViewerError;
pub(crate) mod planning;
mod setup;

use worldrunner_render_post::{AttachmentView, FrameConfig, ResourceRef};
use worldrunner_render_scene::Viewport;
use worldrunner_render_scene::compositor::{ConfiguredFrameRenderer, RendererConfiguration};

#[derive(Clone)]
pub(crate) struct PresentationPolicy {
    pub recipes: bool,
    pub presentation_cap_bytes: Option<u64>,
    pub capture_pool: crate::CapturePoolPolicy,
    pub receiver_gradients: worldrunner_render_scene::compositor::ReceiverGradientReservation,
    pub game: crate::GameRendering,
}

/// The scheduler budget for a host's cap, or for the default when the host sets none.
pub(crate) fn cap_budget(
    cap_bytes: Option<u64>,
) -> worldrunner_render_gpu::configuration::AllocationBudget {
    worldrunner_render_gpu::configuration::AllocationBudget(
        cap_bytes.unwrap_or(crate::DEFAULT_PRESENTATION_CAP_BYTES),
    )
}

pub(crate) fn receiver_reservation(
    shadows: Option<worldrunner_render_scene::shadows::DirectionalShadowSettings>,
) -> worldrunner_render_scene::compositor::ReceiverGradientReservation {
    use worldrunner_render_scene::compositor::ReceiverGradientReservation;
    match shadows {
        None => ReceiverGradientReservation::None,
        Some(settings) if settings.normal_bias_meters == 0.0 => ReceiverGradientReservation::Front,
        Some(_) => ReceiverGradientReservation::Opposing,
    }
}

impl PresentationPolicy {
    fn pool_bytes(&self, settings: &RendererConfiguration) -> Result<Option<u64>, ViewerError> {
        if !self.recipes {
            return Ok(None);
        }
        Ok(Some(self.capture_pool.effective_bytes(
            settings.frame.samples,
            crate::retained::ao_format_from_settings(settings.ssao),
        )?))
    }

    pub(super) fn inventory(
        &self,
        mut settings: RendererConfiguration,
        capture_size: Viewport,
        limits: &wgpu::Limits,
        route: Option<&worldrunner_render_scene::compositor::RouteHandle>,
    ) -> Result<(RendererConfiguration, Option<u64>), ViewerError> {
        settings.receiver_gradients = self.receiver_gradients;
        settings.game_passes = self.game.passes.clone();
        let pool = self.pool_bytes(&settings)?;
        settings.additional = planning::additional(capture_size, pool);
        settings
            .allocations_with_route(route)?
            .validate_budget::<worldrunner_render_post::PostError>(
                limits,
                cap_budget(self.presentation_cap_bytes),
            )?;
        Ok((settings, pool))
    }
}

/// Keep the scene renderer's sRGB contract; copy output adds no new display look.
pub(super) const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

pub(super) struct Presentation {
    pub scheduler: ConfiguredFrameRenderer,
    pub cap_bytes: Option<u64>,
    pub targets: Targets,
    scale: Option<worldrunner_render_plan::post::RenderScale>,
    capture_size: Viewport,
    capture_pool: Option<u64>,
    native_rcas: Option<crate::NativeRcasSettings>,
}

pub(crate) struct SceneReservations {
    pub transient: worldrunner_render_gpu::configuration::AllocationReservation,
    pub resident: worldrunner_render_scene::draw::ResourceReservations,
}

pub(super) struct Targets {
    pub color: wgpu::TextureView,
    pub depth: wgpu::TextureView,
    /// The scene color and depth as frame attachments, made for these views on first use.
    attachments: std::sync::OnceLock<(AttachmentView, AttachmentView)>,
}

pub(super) struct PresentationPlan {
    pub settings: RendererConfiguration,
    scale: Option<worldrunner_render_plan::post::RenderScale>,
    capture_size: Viewport,
    capture_pool: Option<u64>,
}

impl PresentationPlan {
    pub fn new(
        context: &worldrunner_render_scene::device::GpuContext,
        format: wgpu::TextureFormat,
        [size, capture_size]: [Viewport; 2],
        profile: crate::FrameProfile,
        effects: Option<&worldrunner_render_plan::SceneEffects>,
        (policy, route): (
            &PresentationPolicy,
            Option<&worldrunner_render_scene::compositor::RouteHandle>,
        ),
        ui_depth: bool,
    ) -> Result<Self, ViewerError> {
        let (mut settings, scale) =
            setup::configuration(context.device().features(), format, size, profile, effects)?;
        settings.ui_depth = ui_depth;
        let (settings, capture_pool) =
            policy.inventory(settings, capture_size, &context.device().limits(), route)?;
        Ok(Self {
            settings,
            scale,
            capture_size,
            capture_pool,
        })
    }
}

impl Presentation {
    #[cfg(test)]
    pub fn new(
        context: &worldrunner_render_scene::device::GpuContext,
        format: wgpu::TextureFormat,
        [size, capture_size]: [Viewport; 2],
        profile: crate::FrameProfile,
        effects: Option<&worldrunner_render_plan::SceneEffects>,
        policy: &PresentationPolicy,
    ) -> Result<Self, ViewerError> {
        let plan = PresentationPlan::new(
            context,
            format,
            [size, capture_size],
            profile,
            effects,
            (policy, None),
            false,
        )?;
        Self::from_plan(context, plan, size, policy, None, None)
    }

    /// Builds the first renderer generation. `route` lends it the deferred route's targets of the
    /// scene it will draw, so a game target of the same name is the route's texture.
    pub fn from_plan(
        context: &worldrunner_render_scene::device::GpuContext,
        plan: PresentationPlan,
        size: Viewport,
        policy: &PresentationPolicy,
        route: Option<worldrunner_render_scene::compositor::RouteHandle>,
        scene: Option<worldrunner_render_scene::compositor::GameSceneInstance>,
    ) -> Result<Self, ViewerError> {
        let native_rcas = plan.settings.post.native_rcas;
        let scheduler = ConfiguredFrameRenderer::new_with_route(
            context,
            plan.settings,
            cap_budget(policy.presentation_cap_bytes),
            route,
            scene,
        )?;
        let targets = Targets::new(context.device(), &scheduler, size);
        Ok(Self {
            scheduler,
            cap_bytes: policy.presentation_cap_bytes,
            targets,
            scale: plan.scale,
            capture_size: plan.capture_size,
            capture_pool: plan.capture_pool,
            native_rcas,
        })
    }

    pub(super) fn replace_scene(
        &mut self,
        context: &worldrunner_render_scene::device::GpuContext,
        plan: PresentationPlan,
        scene: worldrunner_render_scene::compositor::SceneFrameConfiguration,
    ) -> Result<(), ViewerError> {
        let native_rcas = plan.settings.post.native_rcas;
        self.scheduler
            .replace_scene(context, plan.settings, scene)?;
        self.scale = plan.scale;
        self.capture_size = plan.capture_size;
        self.capture_pool = plan.capture_pool;
        self.native_rcas = native_rcas;
        self.refresh_targets();
        Ok(())
    }

    /// Admit pending work and the whole resident scene, its textures and meshes included, without
    /// touching the active frame graph.
    pub(crate) fn prepare_scene(
        &mut self,
        context: &worldrunner_render_scene::device::GpuContext,
        prepared: &worldrunner_render_scene::draw::PreparedScene,
    ) -> Result<SceneReservations, ViewerError> {
        use worldrunner_render_scene::draw::source_environment;
        let transient = self.scheduler.reserve(
            context,
            source_environment::transient_allocations(prepared.scene())?,
            None,
        )?;
        let resident =
            self.scheduler
                .reserve_resources(context, prepared.resident_allocations(), None)?;
        Ok(SceneReservations {
            transient,
            resident,
        })
    }

    pub fn resize(
        &mut self,
        context: &worldrunner_render_scene::device::GpuContext,
        size: Viewport,
        capture_size: Viewport,
    ) -> Result<(), ViewerError> {
        self.resize_scaled(context, [size, capture_size], self.scale, self.native_rcas)
    }

    pub fn resize_recipe(
        &mut self,
        context: &worldrunner_render_scene::device::GpuContext,
        size: Viewport,
        rcas: Option<crate::NativeRcasSettings>,
    ) -> Result<(), ViewerError> {
        self.resize_scaled(context, [size, size], None, rcas.or(self.native_rcas))
    }

    fn resize_scaled(
        &mut self,
        context: &worldrunner_render_scene::device::GpuContext,
        [size, capture_size]: [Viewport; 2],
        scale: Option<worldrunner_render_plan::post::RenderScale>,
        rcas: Option<crate::NativeRcasSettings>,
    ) -> Result<(), ViewerError> {
        self.scheduler.collect();
        let extent = [size.width, size.height];
        let render = scale
            .map_or(Ok(extent), |scale| scale.extent(extent))
            .map_err(worldrunner_render_post::PostError::from)?;
        if self.scheduler.configuration().frame.output_extent() != extent
            || self.scheduler.configuration().frame.size != render
            || self.capture_size != capture_size
            || self.scheduler.configuration().post.native_rcas != rcas
        {
            let mut settings = self.scheduler.configuration().clone();
            settings.post.native_rcas = rcas;
            settings.frame.size = [size.width, size.height];
            settings.frame.output_size = None;
            if let Some(scale) = scale {
                settings.frame = settings.frame.with_render_extent(
                    scale
                        .extent([size.width, size.height])
                        .map_err(worldrunner_render_post::PostError::from)?,
                );
            }
            settings.additional = planning::additional(capture_size, self.capture_pool);
            self.scheduler.reconfigure(context, settings)?;
            self.targets = Targets::new(context.device(), &self.scheduler, size);
            self.capture_size = capture_size;
        }
        Ok(())
    }

    /// The format every output stage of the frame chain is built for, and so the format of any
    /// texture a frame draws its output into.
    pub fn output_format(&self) -> wgpu::TextureFormat {
        self.scheduler.configuration().output_format
    }

    pub(crate) fn capture_pool_bytes(&self) -> u64 {
        self.capture_pool.unwrap_or(0)
    }

    pub fn present(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        surface: &wgpu::TextureView,
    ) -> Result<(), ViewerError> {
        self.scheduler.encode_output(encoder, surface)?;
        Ok(())
    }

    pub fn refresh_targets(&mut self) {
        self.targets = Targets::from_views(
            self.scheduler.targets().scene().clone(),
            self.scheduler.targets().depth().clone(),
        );
    }
}

fn recipe_allocations(bytes: u64) -> worldrunner_render_gpu::configuration::AllocationSet {
    let mut allocations = worldrunner_render_gpu::configuration::AllocationSet::default();
    allocations.shared_cpu("capture recipe storage reservation", bytes);
    allocations
}

fn capture_allocations(size: Viewport) -> worldrunner_render_gpu::configuration::AllocationSet {
    let mut allocations = worldrunner_render_gpu::configuration::AllocationSet::default();
    let extent = [size.width, size.height];
    allocations.readback("capture staging slots", extent, 4, 3);
    let padded = (u64::from(size.width) * 4).next_multiple_of(256) * u64::from(size.height);
    // Collection holds earlier completed images while unpadding the next mapped read.
    allocations.cpu("capture padded read", padded);
    allocations.cpu(
        "capture completed images",
        u64::from(size.width) * u64::from(size.height) * 4 * 3,
    );
    allocations.counted_at_creation()
}

impl Targets {
    fn new(_device: &wgpu::Device, chain: &ConfiguredFrameRenderer, _size: Viewport) -> Self {
        Self::from_views(
            chain.targets().scene().clone(),
            chain.targets().depth().clone(),
        )
    }

    pub(super) fn from_views(color: wgpu::TextureView, depth: wgpu::TextureView) -> Self {
        Self {
            color,
            depth,
            attachments: std::sync::OnceLock::new(),
        }
    }

    /// The "scene color" and "scene depth" attachments of these targets. A frame borrows the same
    /// two views for as long as the targets last, rather than creating a pair each time.
    pub(super) fn scene_attachments(
        &self,
    ) -> Result<&(AttachmentView, AttachmentView), worldrunner_render_post::FrameError> {
        if let Some(attachments) = self.attachments.get() {
            return Ok(attachments);
        }
        let attachments = (
            AttachmentView::new(ResourceRef::new("scene color"), self.color.texture())?,
            AttachmentView::new(ResourceRef::new("scene depth"), self.depth.texture())?,
        );
        Ok(self.attachments.get_or_init(|| attachments))
    }
}

/// Native presentation and scene attachments have different size contracts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Extents {
    pub surface: Viewport,
    pub render: Viewport,
}

impl Extents {
    pub fn for_device(size: [u32; 2], device: &wgpu::Device) -> Result<Option<Self>, ViewerError> {
        Self::new(size, device.limits().max_texture_dimension_2d)
    }

    pub fn placeholder() -> Self {
        Self {
            surface: Viewport {
                width: 1,
                height: 1,
            },
            render: Viewport {
                width: 1,
                height: 1,
            },
        }
    }

    pub fn new(size: [u32; 2], device_limit: u32) -> Result<Option<Self>, ViewerError> {
        if size.contains(&0) {
            return Ok(None);
        }
        if size.iter().any(|&side| side > device_limit) {
            return Err(ViewerError::SurfaceExtent { size, device_limit });
        }
        let render = bounded_viewport(size, device_limit)
            .ok_or(ViewerError::SurfaceExtent { size, device_limit })?;
        Ok(Some(Self {
            surface: Viewport {
                width: size[0],
                height: size[1],
            },
            render,
        }))
    }
}

/// Uniformly downscale attachments, not the native surface. Round each side to
/// the nearest pixel; projection uses the physical aspect, so rounding cannot
/// change scene geometry's apparent aspect after the full-surface blit.
pub(super) fn bounded_viewport(size: [u32; 2], device_limit: u32) -> Option<Viewport> {
    let longest = *size.iter().max()?;
    let limit = device_limit.min(4096);
    if size.contains(&0) || limit == 0 {
        return None;
    }
    let denominator = u64::from(longest.max(limit));
    let scale = |side| {
        u32::try_from((u64::from(side) * u64::from(limit) + denominator / 2) / denominator)
            .ok()
            .map(|value| value.max(1))
    };
    Some(Viewport {
        width: scale(size[0])?,
        height: scale(size[1])?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_extents_are_preserved_or_rejected_before_configuration() {
        for (physical, render) in [
            ([5120, 2880], [4096, 2304]),
            ([2880, 5120], [2304, 4096]),
            ([8192, 1], [4096, 1]),
            ([257, 241], [257, 241]),
        ] {
            let extents = Extents::new(physical, 8192).unwrap().unwrap();
            assert_eq!([extents.surface.width, extents.surface.height], physical);
            assert_eq!([extents.render.width, extents.render.height], render);
        }
        for physical in [[8193, 100], [100, 8193], [u32::MAX, u32::MAX]] {
            assert!(
                matches!(Extents::new(physical, 8192), Err(ViewerError::SurfaceExtent { size, device_limit: 8192 }) if size == physical)
            );
        }
        assert_eq!(Extents::new([0, u32::MAX], 8192).unwrap(), None);
        assert!(matches!(
            Extents::new([1, 1], 0),
            Err(ViewerError::SurfaceExtent { .. })
        ));
        assert_eq!(
            bounded_viewport([u32::MAX, 8000], 8192),
            Some(Viewport {
                width: 4096,
                height: 1
            })
        );
    }

    #[test]
    fn zero_area_suspends_and_oversized_extents_are_bounded() {
        assert_eq!(bounded_viewport([0, 100], 8192), None);
        assert_eq!(bounded_viewport([100, 0], 8192), None);
        assert_eq!(bounded_viewport([100, 100], 0), None);
        assert_eq!(
            bounded_viewport([5120, 2880], 8192),
            Some(Viewport {
                width: 4096,
                height: 2304
            })
        );
        assert_eq!(
            bounded_viewport([500, 900], 256),
            Some(Viewport {
                width: 142,
                height: 256
            })
        );
        assert_eq!(
            bounded_viewport([257, 241], 8192),
            Some(Viewport {
                width: 257,
                height: 241
            })
        );
    }
}
