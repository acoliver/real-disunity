//! Opt-in cascaded directional shadows for generic environment geometry.
//!
//! A retained [`ShadowedScene`] uploads geometry once and submits cascade depth passes
//! followed by a lit pass. Depth fitting is opt-in and adds GPU readback according
//! to its adoption policy; the default performs no readback. Alpha masks,
//! double-sided materials, instancing and camera-facing billboards use the same
//! geometry/material code in both passes. Terrain casts and receives through the
//! same scheduler, including planar water receivers.
//!
//! ```no_run
//! use worldrunner_render_post::{AttachmentView, ResourceRef, ToneMap};
//! use worldrunner_render_scene::{compositor::{ColorDepth, FrameRenderer}, device::GpuContext, offscreen::OffscreenTarget, shadows::*};
//! # fn frame(context: &GpuContext, scene: &worldrunner_render_plan::RenderScene,
//! #          view: &worldrunner_render_scene::SceneView) -> Result<(), ShadowError> {
//! let settings = DirectionalShadowSettings {
//!     focus_meters: [0.0, 0.0, 0.0].into(),
//!     half_extent_meters: 4.0,
//!     depth_half_extent_meters: 4.0,
//!     resolution: 1024,
//!     depth_bias: 0.001,
//!     normal_bias_meters: 0.01,
//!         refresh_policy: worldrunner_render_shadow::CascadeRefreshPolicy::default(),
//! };
//! let image = capture_scene_shadowed(context, scene, view, settings)?;
//!
//! // Retain these for subsequent views/lighting changes, with no reupload. The host owns the
//! // HDR frame renderer: the scene draws into its `Rgba16Float` targets and its tone stage
//! // encodes the image into the capture target.
//! let upload = worldrunner_render_scene::draw::PreparedScene::new(scene)?;
//! let receivers = ShadowedTarget::new(OffscreenTarget::SCENE_FORMAT, 1);
//! let mut renderer = ShadowedScene::new(context, upload, settings, receivers)?;
//! let viewport = view.viewport();
//! let mut scheduler = FrameRenderer::hdr(
//!     context, [viewport.width, viewport.height], OffscreenTarget::COLOR_FORMAT, 1,
//!     ToneMap::Clamp, scene.effects())?;
//! let mut target = OffscreenTarget::new(context.device(), viewport)?;
//! let prepared = context.submission().prepare(context.device(), |encoder, _| {
//!     let color = AttachmentView::new(ResourceRef::new("scene color"), scheduler.targets().scene().texture())?;
//!     let depth = AttachmentView::new(ResourceRef::new("scene depth"), scheduler.targets().depth().texture())?;
//!     renderer.encode_with(context, view, ColorDepth { color: &color, depth: &depth }, encoder, &mut scheduler)?;
//!     scheduler.encode_output(encoder, target.color_view())?;
//!     target.encode_readback(encoder)?;
//!     Ok::<_, ShadowError>(())
//! }).map_err(worldrunner_render_gpu::submission::PrepareError::into_error)?;
//! let image = target.read_encoded(context, prepared.submit()?.index()?)?;
//! # Ok(())
//! # }
//! ```

/// The scene GPU and declared split settings the cascade preparation reads through.
#[derive(Clone, Copy)]
pub(crate) struct CasterScene<'a> {
    pub gpu: &'a SceneGpu,
    pub effects: &'a SceneEffects,
    pub settings: DirectionalShadowSettings,
}

/// The measured depth range and fit to cascade before casters are fitted.
pub(crate) struct CascadeFitting {
    pub range: sdsm::DepthRange,
    pub fit: sdsm::RangeFit,
}

/// The scene casters and objects the terrain prepass, shadow passes and object casters draw.
#[derive(Clone, Copy)]
pub(crate) struct TerrainCasters<'a> {
    pub gpu: &'a SceneGpu,
    pub caster: &'a terrain_caster::TerrainCaster,
    pub objects: Option<&'a crate::object::program::Context>,
}

/// The frame geometry and selected pipelines the terrain preparation prepares.
#[derive(Clone, Copy)]
pub(crate) struct TerrainFrame<'a> {
    pub screen: Option<&'a crate::scene_metadata::Geometry>,
    pub selected: &'a ScenePipelines,
    pub frame: &'a FrameUniform,
}

mod capture;
mod frame;
mod lent;
pub(crate) use capture::capture_sources;
mod cascades;
mod refresh;
mod resources;
pub(crate) use resources::SHADOW_UNIFORM_BYTES;
#[cfg(test)]
pub(crate) use resources::depth_source as caster_source;
#[cfg(test)]
pub(crate) use resources::shadowed_terrain_source;
pub(crate) use resources::{
    SHADOWED_WGSL, depth_source, layout as local_receiver_layout, receiver_sources,
};

mod settings;
mod terrain_caster;
#[cfg(test)]
pub(crate) use terrain_caster::TerrainCaster;

pub mod sdsm;
pub(crate) fn water_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    resources::layout(device)
}

pub use worldrunner_render_shadow::CascadeRefreshPolicy;

pub use settings::{DirectionalShadowSettings, MAX_SHADOW_RESOLUTION};

use worldrunner_render_plan::{RenderScene, SceneEffects};
use worldrunner_render_post::BorrowedFeature;

use crate::compositor::ColorDepth;
use crate::device::GpuContext;
use crate::draw::{DrawError, SceneGpu};
use crate::frame::{FrameError, FrameUniform};
use crate::offscreen::{OffscreenError, OffscreenTarget, RgbaImage};
use crate::renderer::ScenePipelines;
use crate::view::SceneView;
use resources::ShadowMap;

/// An opt-in shadow request could not be prepared.
#[derive(Debug, thiserror::Error)]
pub enum ShadowError {
    #[error(transparent)]
    Submission(#[from] worldrunner_render_gpu::submission::SubmitError),
    #[error(transparent)]
    DepthFitting(#[from] sdsm::SdsmError),
    /// Settings must describe a finite, representable coverage box and biases.
    #[error("invalid directional shadow fit or bias settings")]
    InvalidSettings,
    #[error(transparent)]
    Post(#[from] worldrunner_render_post::PostError),
    #[error(transparent)]
    Schedule(#[from] worldrunner_render_post::FrameError),
    /// Resolution exceeds the explicit resource ceiling or device limit.
    #[error("shadow resolution {requested} is outside 1..={limit}")]
    Resolution {
        /// Requested square texture dimension.
        requested: u32,
        /// Effective maximum dimension.
        limit: u32,
    },
    /// Shared GPU resource validation rejected the allocation.
    #[error(transparent)]
    DepthMap(#[from] worldrunner_render_shadow::DepthMapError),
    #[error(transparent)]
    Memory(#[from] worldrunner_render_gpu::census::MemoryRefusal),
    /// The bounded stock shader supports up to four cascades.
    #[error("directional shadows support one to four cascades")]
    UnsupportedCascades,
    /// A scene feature does not yet participate in the opt-in shadow passes.
    #[error("directional shadows do not support {0}")]
    UnsupportedFeature(&'static str),
    /// Scene upload failed.
    #[error(transparent)]
    Draw(#[from] DrawError),
    /// Frame lighting could not be derived.
    #[error(transparent)]
    Frame(#[from] FrameError),
    /// Target allocation or readback failed.
    #[error(transparent)]
    Offscreen(#[from] OffscreenError),
}

impl ShadowError {
    /// The census refusal that stopped a shadow pass or the preparation of its scene.
    #[must_use]
    pub fn memory_refusal(&self) -> Option<&worldrunner_render_gpu::census::MemoryRefusal> {
        match self {
            Self::Memory(refusal)
            | Self::DepthMap(worldrunner_render_shadow::DepthMapError::Memory(refusal)) => {
                Some(refusal)
            }
            Self::Schedule(error) => error.memory_refusal(),
            Self::Draw(error) | Self::Offscreen(OffscreenError::Draw(error)) => {
                error.memory_refusal()
            }
            Self::Post(error)
            | Self::Offscreen(
                OffscreenError::Post(error)
                | OffscreenError::Output(worldrunner_render_post::ReadbackError::Config(error)),
            ) => error.memory_refusal(),
            _ => None,
        }
    }
}

/// The colour attachments a [`ShadowedScene`]'s receivers draw into, and the retained
/// generation whose unchanged streamed chunk buffers it shares.
#[derive(Clone, Copy, Debug)]
pub struct ShadowedTarget<'a> {
    /// Colour attachment format of the receivers.
    pub format: wgpu::TextureFormat,
    /// Sample count of the colour and depth attachments.
    pub samples: u32,
    /// Whether the receivers also write the object-motion residual for a frame renderer with
    /// TAA resident, as [`ScenePipelineOptions::taa_velocity`](crate::renderer::ScenePipelineOptions::taa_velocity) does.
    pub velocity: bool,
    /// The preceding retained generation, or `None` for a scene uploaded whole.
    pub previous: Option<&'a SceneGpu>,
}

impl ShadowedTarget<'_> {
    /// Receivers drawing into `format` with `samples` samples, writing no velocity and sharing
    /// nothing with an earlier generation.
    #[must_use]
    pub const fn new(format: wgpu::TextureFormat, samples: u32) -> Self {
        Self {
            format,
            samples,
            velocity: false,
            previous: None,
        }
    }
}

/// Reusable resident scene, pipelines and a bounded directional depth array.
///
/// Attachment views must belong to the supplied context, match the view's
/// viewport and the receiver pipelines' colour/sample contract (its [`ShadowedTarget`]),
/// with `Depth32Float` depth. This is also usable without an offscreen target by a compatible
/// viewer.
#[derive(Debug)]
pub struct ShadowedScene {
    gpu: SceneGpu,
    pipelines: ScenePipelines,
    /// The object casters on the program runtime the receivers' objects draw with.
    object_caster: crate::object::program::Context,
    terrain_caster: terrain_caster::TerrainCaster,
    caster_slope_bits: u32,
    depth_frames: Vec<(
        worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
        crate::draw::decals::EmptyGroup,
    )>,
    depth_slots: Vec<
        Vec<(
            worldrunner_render_gpu::census::Tracked<wgpu::Buffer>,
            crate::draw::decals::EmptyGroup,
        )>,
    >,
    _depth_zero_lights: Vec<worldrunner_render_gpu::census::Tracked<wgpu::Buffer>>,
    frame_slot: usize,
    shadow_layout: wgpu::BindGroupLayout,
    map: ShadowMap,
    settings: DirectionalShadowSettings,
    shadows_enabled: bool,
    refresh: std::sync::Arc<parking_lot::RwLock<refresh::RefreshCache>>,
    depth_fitting: Option<sdsm::scene::SceneDepthFitting>,
    effects: SceneEffects,
}

impl ShadowedScene {
    /// Describes object draws from each cascade's last recorded shadow pass.
    pub fn shadow_caster_report(&self) -> crate::draw::ShadowCasterReport {
        self.gpu.shadow_caster_report(&self.object_caster)
    }

    /// Select a live admission's slot; reuse only after that submission completes.
    pub fn select_frame_slot(&mut self, slot: usize) {
        self.frame_slot = slot;
        self.gpu.select_frame_slot(slot);
        self.depth_frames = self.depth_slots[slot].clone();
        self.map.select_frame_slot(slot);
    }
    /// Validates the opt-in contract, then builds receiver pipelines for `target` and uploads
    /// `prepared`, sharing unchanged streamed chunk buffers with `target.previous`.
    pub fn new(
        context: &GpuContext,
        prepared: crate::draw::PreparedScene,
        settings: DirectionalShadowSettings,
        target: ShadowedTarget<'_>,
    ) -> Result<Self, ShadowError> {
        let ShadowedTarget {
            format,
            samples,
            velocity,
            previous,
        } = target;
        let scene = prepared.scene().clone();
        let scene = &scene;
        worldrunner_render_post::FrameConfig::new([1, 1], format, samples)
            .validate_adapter(context.adapter())?;
        settings.validate(&context.device().limits())?;
        settings::validate_scene(scene)?;
        settings.validate_light(scene.effects().ok_or(ShadowError::UnsupportedFeature(
            "shadows require an environmental profile",
        ))?)?;
        let effects = scene.effects().expect("validated effects");
        let sampling = effects.shadows().sampling();
        let shadow_layout = resources::layout(context.device());
        let pipelines = resources::receiver_pipelines(
            context,
            scene,
            crate::renderer::SceneTarget { format, samples },
            velocity,
            &shadow_layout,
        )?;
        let object_caster = resources::object_caster(&pipelines, settings, sampling);
        let terrain_caster = resources::terrain_caster(context, &pipelines, settings, sampling);
        let gpu = SceneGpu::upload(
            context.device(),
            context.submission(),
            prepared,
            &pipelines,
            previous,
        )?;
        let empty_palette = gpu.empty_decal_palette();
        let (depth_frames, first_zero_lights) =
            resources::depth_frames(context, pipelines.frame_layout(), &empty_palette)?;
        let layers = settings::cascade_layers(Some(effects));
        let map = ShadowMap::new(context, settings, &shadow_layout, layers)?;
        let (second_frames, second_zero_lights) =
            resources::depth_frames(context, pipelines.frame_layout(), &empty_palette)?;
        let (third_frames, third_zero_lights) =
            resources::depth_frames(context, pipelines.frame_layout(), &empty_palette)?;
        let depth_slots = vec![depth_frames.clone(), second_frames, third_frames];
        let depth_zero_lights = vec![first_zero_lights, second_zero_lights, third_zero_lights];
        Ok(Self {
            gpu,
            pipelines,
            object_caster,
            terrain_caster,
            caster_slope_bits: resources::slope_bias(sampling).to_bits(),
            depth_slots,
            depth_frames,
            _depth_zero_lights: depth_zero_lights,
            frame_slot: 0,
            depth_fitting: None,
            refresh: std::sync::Arc::default(),
            shadow_layout,
            map,
            settings,
            shadows_enabled: true,
            effects: effects.clone(),
        })
    }

    /// Owned counts from the most recently submitted main-camera pass.
    pub fn view_stats(&self) -> crate::draw::ViewStats {
        self.gpu.view_stats()
    }

    /// Enables directional shadows for subsequent encodes. Defaults to enabled.
    /// Disabled frames skip caster passes and receiver sampling, retaining cached maps.
    pub fn set_shadows_enabled(&mut self, enabled: bool) {
        self.shadows_enabled = enabled;
    }

    /// Reports whether directional shadows are enabled for this resident scene.
    pub fn shadows_enabled(&self) -> bool {
        self.shadows_enabled
    }

    /// Owned counts from the most recently submitted shadow cascade zero.
    pub fn shadow_view_stats(&self) -> crate::draw::ViewStats {
        self.gpu.shadow_view_stats()
    }

    /// Owned counts for a particular submitted cascade.
    pub fn cascade_view_stats(&self, index: usize) -> crate::draw::ViewStats {
        self.gpu.cascade_view_stats(index)
    }

    /// Returns the resident scene for handle-based placement edits.
    pub fn scene_mut(&mut self) -> &mut SceneGpu {
        &mut self.gpu
    }

    /// The resident scene with the pipelines its material bind groups are built against, for
    /// appending resources.
    pub fn scene_and_pipelines_mut(&mut self) -> (&mut SceneGpu, &ScenePipelines) {
        (&mut self.gpu, &self.pipelines)
    }

    /// Updates fit/bias, recreating only the map if its resolution changes.
    /// A rejected update leaves the current settings and resources intact.
    pub fn set_settings(
        &mut self,
        context: &GpuContext,
        settings: DirectionalShadowSettings,
    ) -> Result<(), ShadowError> {
        settings.validate(&context.device().limits())?;
        settings.validate_light(&self.effects)?;
        if settings.resolution != self.settings.resolution {
            self.map = ShadowMap::new(
                context,
                settings,
                &self.shadow_layout,
                self.map.depth.layers(),
            )?;
        }
        if self.settings != settings {
            self.invalidate_shadows();
        }
        self.settings = settings;
        Ok(())
    }

    /// Changes lighting and cascade policy without uploading geometry again.
    /// Changed layer counts are allocated at the next ordinary encode. When depth
    /// fitting is enabled, rendering instead returns [`sdsm::SdsmError::CascadeLayers`]
    /// before encoding. Rebuild the renderer or disable fitting to change layer counts.
    pub fn set_effects(&mut self, effects: &SceneEffects) -> Result<(), ShadowError> {
        self.validate_effects_update(effects)?;
        self.install_effects(effects);
        Ok(())
    }

    fn validate_effects_update(&self, effects: &SceneEffects) -> Result<(), ShadowError> {
        settings::validate_effects(effects)?;
        if effects.ssao().is_some() != self.pipelines.ssao {
            return Err(FrameError::UnsupportedEffect("SSAO").into());
        }
        self.settings.validate_light(effects)?;
        if self.effects.ssao() != effects.ssao() {
            return Err(worldrunner_render_post::FrameError::SsaoSettings(
                "SSAO settings are immutable; rebuild the frame profile and resident scene",
            )
            .into());
        }
        if self.effects.water_bodies() != effects.water_bodies() {
            return Err(worldrunner_render_post::FrameError::WaterSettings(
                "water settings are immutable; rebuild the profile and resident",
            )
            .into());
        }
        self.gpu.validate_ssr_settings(effects.ssr())?;
        self.gpu.validate_contours(effects.contours())?;
        Ok(())
    }

    fn install_effects(&mut self, effects: &SceneEffects) {
        self.gpu
            .set_ssr_settings(effects.ssr().copied())
            .expect("validated reflection settings");
        self.gpu
            .set_contours(effects.contours().clone())
            .expect("validated contour styles");
        if self.effects.shadows() != effects.shadows() {
            self.invalidate_shadows();
        }
        self.effects = effects.clone();
    }

    fn validate_scheduler(
        scheduler: &crate::compositor::FrameRenderer,
        pipelines: &ScenePipelines,
        effects: &SceneEffects,
    ) -> Result<(), ShadowError> {
        scheduler.validate_ssao(pipelines, effects.ssao())?;
        scheduler.validate_water(effects.water_bodies())?;
        scheduler.validate_ssr(effects.ssr())?;
        scheduler.validate_post(
            crate::post::settings(effects)
                .map_err(|_| FrameError::UnsupportedEffect("post settings"))?,
        )?;
        Ok(())
    }

    /// Encodes all uploads and passes without submitting, for composition with output.
    /// The host's retained scheduler serves both scene and output composition.
    /// Requires the active transaction encoder. Resident publication happens on
    /// submission; dropping the prepared frame discards its publications.
    /// Checked attachments retain their selected mip and array layer.
    pub fn encode_with(
        &mut self,
        context: &GpuContext,
        view: &SceneView,
        attachments: ColorDepth<'_>,
        encoder: &mut wgpu::CommandEncoder,
        scheduler: &mut crate::compositor::FrameRenderer,
    ) -> Result<(), ShadowError> {
        let input = frame::FitInput {
            scheduler,
            fitting: None,
        };
        self.encode_fitted(context, view, attachments, encoder, input)
    }

    /// Admitted player program draws are drawn by the configured compositor only. Admitted
    /// offscreen operations are taken by the frame and run before its first pass.
    fn refuse_programs(&self) -> Result<(), ShadowError> {
        if self.gpu.has_programs() {
            return Err(ShadowError::UnsupportedFeature("player programs"));
        }
        Ok(())
    }

    fn prepare_cascades(
        scene: CasterScene<'_>,
        view: &SceneView,
        sun: glam::Vec3,
        fitting: Option<CascadeFitting>,
    ) -> Result<cascades::CascadeViews, ShadowError> {
        let CasterScene {
            gpu,
            effects,
            settings,
        } = scene;
        match fitting {
            Some(fitting) => cascades::CascadeViews::fitted(
                cascades::CascadeScene { gpu, effects },
                view,
                settings,
                sun,
                (fitting.range, fitting.fit),
            ),
            None => cascades::CascadeViews::new(gpu, view, effects, settings, sun),
        }
    }

    fn update_caster_pipelines(&mut self, context: &GpuContext) {
        let sampling = self.effects.shadows().sampling();
        let bits = resources::slope_bias(sampling).to_bits();
        if bits != self.caster_slope_bits {
            self.object_caster = resources::object_caster(&self.pipelines, self.settings, sampling);
            self.terrain_caster =
                resources::terrain_caster(context, &self.pipelines, self.settings, sampling);
            self.caster_slope_bits = bits;
        }
    }

    /// Prepares the terrain for every pass of the frame before any opens: the prepass, the
    /// forward pass, and the casters of the cascades, and the objects of the prepass, the forward
    /// pass and, when the frame has shadow passes, the cascades.
    fn prepare_terrain_passes(
        casters: TerrainCasters<'_>,
        terrain: TerrainFrame<'_>,
    ) -> Result<(), ShadowError> {
        let TerrainCasters {
            gpu,
            caster,
            objects,
        } = casters;
        let TerrainFrame {
            screen,
            selected,
            frame,
        } = terrain;
        if let Some(screen) = screen {
            gpu.prepare_terrain(screen.prepass_pipelines(), frame)?;
            gpu.prepare_objects(screen.prepass_pipelines(), frame)?;
        }
        gpu.prepare_forward_geometry(selected, frame)?;
        gpu.prepare_blends(selected, frame)?;
        gpu.prepare_celestial(frame)?;
        // A frame without shadow passes draws no object casters.
        if let Some(objects) = objects {
            gpu.prepare_object_context(objects)?;
        }
        caster.pipeline().map_err(|error| {
            worldrunner_render_post::FrameError::FeaturePreparation {
                feature: "terrain shadow caster",
                reason: error.to_string(),
            }
        })?;
        Ok(())
    }

    fn replacement_map(&self, context: &GpuContext) -> Result<Option<ShadowMap>, ShadowError> {
        let count = settings::cascade_layers(Some(&self.effects));
        if self.map.depth.layers() == count {
            return Ok(None);
        }
        Ok(Some(ShadowMap::new(
            context,
            self.settings,
            &self.shadow_layout,
            count,
        )?))
    }
}

/// Uploads, shadow-renders and reads a scene, without encoding or filesystem I/O.
/// For repeated frames retain [`ShadowedScene`] and [`OffscreenTarget`] instead.
pub fn capture_scene_shadowed(
    context: &GpuContext,
    scene: &RenderScene,
    view: &SceneView,
    settings: DirectionalShadowSettings,
) -> Result<RgbaImage, ShadowError> {
    settings.validate(&context.device().limits())?;
    settings::validate_scene(scene)?;
    let effects = scene.effects().ok_or(ShadowError::UnsupportedFeature(
        "shadows require an environmental profile",
    ))?;
    settings.validate_light(effects)?;
    let mut target = OffscreenTarget::with_max_readback_bytes(
        context.device(),
        context.submission().census(),
        view.viewport(),
        crate::offscreen::DEFAULT_MAX_READBACK_BYTES,
    )?;
    let mut renderer = ShadowedScene::new(
        context,
        crate::draw::PreparedScene::new(scene)?,
        settings,
        ShadowedTarget::new(OffscreenTarget::SCENE_FORMAT, 1),
    )?;
    let mut scheduler = crate::offscreen::scheduler::renderer_for_exposure(
        context,
        view.viewport(),
        effects.grading().exposure_micro,
    )?;
    let prepared = context
        .submission()
        .prepare(context.device(), |encoder, _| {
            let (color, depth) = crate::offscreen::scheduler::scene_attachments(&scheduler)?;
            renderer.encode_with(
                context,
                view,
                ColorDepth {
                    color: &color,
                    depth: &depth,
                },
                encoder,
                &mut scheduler,
            )?;
            scheduler.encode_output(encoder, target.color_view())?;
            target.encode_readback(encoder)?;
            Ok::<_, ShadowError>(())
        })
        .map_err(worldrunner_render_gpu::submission::PrepareError::into_error)?;
    let submission = prepared.submit()?.index()?;
    Ok(target.read_encoded(context, submission)?)
}

#[cfg(test)]
mod test_hooks;
#[cfg(test)]
pub(crate) use test_hooks::{object_casters, wind_test_pipelines};
#[cfg(test)]
mod tests;

impl From<std::convert::Infallible> for ShadowError {
    fn from(value: std::convert::Infallible) -> Self {
        match value {}
    }
}

/// The uniform a shadow caster pass draws with: the light's own matrix and nothing of the
/// viewer's sub-pixel jitter, which would make cascade edges move with the camera. The material
/// mip bias is a screen-space policy for the reconstructed view, so a light-view raster uses 0.
pub(crate) fn light_frame(frame: &FrameUniform, matrix: glam::Mat4) -> FrameUniform {
    FrameUniform {
        // Directional light fits use right-handed views independently of the viewer.
        view_convention: worldrunner_camera::ViewConvention::RIGHT_HANDED,
        view_projection: matrix,
        temporal: None,
        material_mip_bias: 0.0,
        ..*frame
    }
}
