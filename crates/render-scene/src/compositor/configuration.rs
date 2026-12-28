//! Complete stock configuration replacement, including effect bindings and history.
mod build;
mod scene_install;
#[cfg(test)]
#[path = "ssr_census_tests.rs"]
mod ssr_census_tests;
pub use scene_install::{EnvironmentBindings, SceneFrameConfiguration};
use scene_install::{FrameContinuity, Replacement};
mod encoding;
use build::{Carried, allocate};
mod retained;
pub(crate) mod snapshots;
use super::FrameRenderer;
use crate::device::GpuContext;
pub use encoding::FrameEncoding;
use worldrunner_render_gpu::configuration::{
    AllocationBudget, AllocationBudgetPolicy, AllocationSet, Configuration, ConfigurationError,
};
use worldrunner_render_post::{
    FrameConfig, HdrPostSettings, PostError, TimingMode, ToneMap, ToneMapOutput,
};

/// One stock replacement description. Physical effect storage retains three slots;
/// `frame_slots` selects how many slots the host may admit, without aliasing them.
#[derive(Clone, Debug)]
pub struct RendererConfiguration {
    pub frame: FrameConfig,
    pub clear_color: wgpu::Color,
    pub output_format: wgpu::TextureFormat,
    /// The fixed exposure the output stage applies to the `Rgba16Float` frame.
    pub exposure: f64,
    /// The display curve the output stage applies to the `Rgba16Float` frame.
    pub tone_map: ToneMap,
    pub post: HdrPostSettings,
    pub ssao: Option<worldrunner_render_plan::SceneSsao>,
    pub ssr: Option<worldrunner_render_plan::SceneSsr>,
    /// Shadow depth fitting reduces the depth and normal prepass, which this frame then owns
    /// and pairs with Opaque, as for SSAO and SSR.
    pub depth_fitting: Option<worldrunner_render_plan::SceneDepthFitting>,
    /// Upper bound for dynamically present shadow receiver displacements.
    pub receiver_gradients: super::ReceiverGradientReservation,
    pub water: Vec<worldrunner_render_plan::SceneWaterBody>,
    /// Reserve the existing frame-depth snapshots for depth-tested UI.
    pub ui_depth: bool,
    /// Reserve the pre-alpha depth snapshot so stock blended meshes can draw.
    /// A scene with a stock blended material needs this.
    pub mesh_alpha: bool,
    /// Reserve slot-local visible-object ID targets. Storage is allocated only for live IDs.
    pub contour_ids: bool,
    pub frame_slots: usize,
    pub timing: TimingMode,
    /// Host-owned persistent storage, staging, readbacks and CPU accumulation.
    pub additional: AllocationSet,
    /// The game's inventoried feature factories. Each is registered on every renderer generation
    /// this configuration builds, on allocation and after every replacement. Empty by default,
    /// which leaves every frame as the stock frame.
    pub game_passes: super::GamePasses,
}
impl RendererConfiguration {
    /// Request-owned replay targets, charged to the host capture reservation.
    pub fn capture_term_allocations(size: [u32; 2]) -> AllocationSet {
        super::terms::TermCapture::allocations(size)
    }

    /// A single-sample `Rgba16Float` frame of `size` with unit exposure, `tone_map` and no
    /// effects, written to `output_format`.
    pub fn new(size: [u32; 2], output_format: wgpu::TextureFormat, tone_map: ToneMap) -> Self {
        Self {
            frame: FrameConfig::new(size, wgpu::TextureFormat::Rgba16Float, 1),
            clear_color: wgpu::Color::BLACK,
            output_format,
            exposure: 1.0,
            tone_map,
            post: HdrPostSettings::default(),
            ssao: None,
            ssr: None,
            depth_fitting: None,
            receiver_gradients: super::ReceiverGradientReservation::Opposing,
            water: Vec::new(),
            ui_depth: false,
            mesh_alpha: false,
            contour_ids: false,
            frame_slots: 3,
            timing: TimingMode::Disabled,
            additional: AllocationSet::default(),
            game_passes: super::GamePasses::default(),
        }
    }
    fn needs_before_alpha_depth(&self) -> bool {
        self.mesh_alpha && snapshots::stock_reflections(self)
    }

    pub fn allocations(&self) -> AllocationSet {
        self.allocations_with_history(false)
    }
    /// Allocations for a new scene generation, excluding the retained timing ring.
    pub fn new_scene_allocations_with_route(
        &self,
        route: Option<&crate::compositor::RouteHandle>,
    ) -> Result<AllocationSet, PostError> {
        self.generation_plan(false, None, route)
    }
    /// Inventory allocations after excluding game targets borrowed from a deferred route.
    pub fn allocations_with_route(
        &self,
        route: Option<&crate::compositor::RouteHandle>,
    ) -> Result<AllocationSet, PostError> {
        let borrowed = self
            .game_passes
            .route_targets(&self.frame, route.map_or(&[], |handle| handle.targets()))?;
        Ok(self.full_inventory(false, &borrowed))
    }
    /// The inventory of one generation when it replaces the one whose game targets are `previous`.
    fn allocations_after(
        &self,
        previous: Option<&super::game::TargetStore>,
        borrowed: &[&'static str],
    ) -> AllocationSet {
        let mut set = worldrunner_render_post::allocation::target_allocations(
            self.frame,
            self.post.resolve.active_taa().is_some(),
        );
        set.extend(worldrunner_render_post::allocation::post_allocations(
            self.frame, self.post,
        ));
        screen_allocations(self, &mut set);
        if self.contour_ids {
            set.extend(worldrunner_render_post::allocation::contour_allocations(
                self.frame, self.post,
            ));
            let mut ids = AllocationSet::default();
            ids.texture(
                "contour IDs",
                [self.frame.size[0], self.frame.size[1], 1],
                crate::contours::FORMAT,
                [1, self.frame.samples],
                3,
            );
            set.extend(ids.counted_at_creation());
        }
        snapshots::allocations(self, &mut set);
        set.extend(
            self.game_passes
                .allocations(&self.frame, previous, borrowed),
        );
        set.extend(self.additional.clone());
        set
    }
    /// Includes exposure storage preserved by an earlier post-processing generation.
    pub fn allocations_with_history(&self, retained_effect_history: bool) -> AllocationSet {
        self.full_inventory(retained_effect_history, &[])
    }
    fn timing_ring(&self, features: wgpu::Features) -> Option<AllocationSet> {
        (self.timing != TimingMode::Disabled && features.contains(wgpu::Features::TIMESTAMP_QUERY))
            .then(worldrunner_render_post::allocation::timing_allocations)
    }
    fn full_inventory(
        &self,
        retained_effect_history: bool,
        borrowed: &[&'static str],
    ) -> AllocationSet {
        let mut set = self.inventory_after(retained_effect_history, None, borrowed);
        if self.timing != TimingMode::Disabled {
            set.extend(worldrunner_render_post::allocation::timing_allocations());
        }
        set
    }
    fn inventory_after(
        &self,
        retained_effect_history: bool,
        previous: Option<&super::game::TargetStore>,
        borrowed: &[&'static str],
    ) -> AllocationSet {
        let mut allocations = self.allocations_after(previous, borrowed);
        if retained_effect_history && !self.post.enabled() {
            allocations.extend(worldrunner_render_post::allocation::exposure_allocations());
            let mut staging = AllocationSet::default();
            staging.buffer("exposure staging", 16, 3);
            allocations.extend(staging.counted_at_creation());
        }
        allocations
    }
    fn generation_plan(
        &self,
        retained_effect_history: bool,
        previous: Option<&super::game::TargetStore>,
        route: Option<&crate::compositor::RouteHandle>,
    ) -> Result<AllocationSet, PostError> {
        let borrowed = self
            .game_passes
            .route_targets(&self.frame, route.map_or(&[], |handle| handle.targets()))?;
        Ok(self.inventory_after(retained_effect_history, previous, &borrowed))
    }
    fn prepass_metadata(&self) -> Option<super::depth_reuse::Prepass> {
        super::depth_reuse::prepass_metadata(
            self.ssao,
            self.ssr
                .as_ref()
                .filter(|_| !self.game_passes.stock_replacement().reflections),
            self.depth_fitting.is_some(),
        )
    }
    /// Checks the enabled device, attachment formats, and game declarations against an optional route.
    pub fn validate(
        &self,
        context: &GpuContext,
        route: Option<&crate::compositor::RouteHandle>,
    ) -> Result<(), PostError> {
        super::validate_clear(self.clear_color)?;
        self.frame.validate_adapter(context.adapter())?;
        self.frame.validate_device(context.device())?;
        self.post.validate()?;
        if self.timing == TimingMode::Required
            && !context
                .device()
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY)
        {
            return Err(PostError::UnsupportedProfile("timestamp-query capability"));
        }
        if !(1..=3).contains(&self.frame_slots) {
            return Err(PostError::UnsupportedProfile("frame slot count"));
        }
        self.game_passes.validate(
            &self.frame,
            &context.device().limits(),
            context.device().features(),
            route.map_or(&[], |handle| handle.targets()),
        )?;
        if self.contour_ids {
            crate::contours::validate_format(
                context
                    .adapter()
                    .get_texture_format_features(crate::contours::FORMAT),
                self.frame.samples,
            )?;
        }
        self.post.validate_frame(self.frame)?;
        ToneMapOutput::new(self.output_format, self.exposure, self.tone_map)?;
        if self.frame.format != wgpu::TextureFormat::Rgba16Float {
            return Err(PostError::CopySourceFormat(self.frame.format));
        }
        if let Some(ssao) = &self.ssao {
            crate::ssao::validate_settings(ssao)?;
        }
        if let Some(ssr) = &self.ssr {
            crate::ssr::validate_settings(ssr)?;
            if ssr.enabled {
                crate::ssr::validate_extent(self.frame, ssr, &context.device().limits())?;
            }
        }
        for water in &self.water {
            crate::water::validate_settings(water)?;
        }
        Ok(())
    }
}
fn screen_allocations(settings: &RendererConfiguration, set: &mut AllocationSet) {
    let [w, h] = settings.frame.size;
    if settings.prepass_metadata().is_some() {
        set.texture(
            "prepass normals",
            [w, h, 1],
            wgpu::TextureFormat::Rgba16Float,
            [1, 1],
            1,
        );
        set.texture(
            "prepass depth",
            [w, h, 1],
            wgpu::TextureFormat::Depth32Float,
            [1, 1],
            1,
        );
        if settings.frame.samples == 1 {
            if let Some(receiver) = settings.receiver_gradients.layout() {
                set.extend(receiver.allocations(settings.frame.size));
            }
            // Combined scene depth costs two float planes; relief also retains its own prepass.
            // The frame depth's creation charges both planes.
            let mut ownership = AllocationSet::default();
            ownership.texture(
                "scene depth ownership reserve",
                [w, h, 1],
                wgpu::TextureFormat::Depth32Float,
                [1, 1],
                1,
            );
            set.extend(ownership.counted_at_creation());
        }
        // Depth-only frames keep every stage for features that declare reads of them, and
        // add the constant occlusion texel their receivers bind.
        if settings.prepass_metadata() == Some(super::depth_reuse::Prepass::DepthOnly) {
            set.texture(
                "neutral ambient occlusion",
                [1, 1, 1],
                wgpu::TextureFormat::R32Float,
                [1, 1],
                1,
            );
        }
        occlusion_allocations(settings, set);
        screen_hierarchy_allocations(settings, set);
        set.buffer("screen uniform", 224, 1);
        set.buffer("screen staging", 224, 3);
    }
    reflection_allocations(settings, set);
}
fn occlusion_allocations(settings: &RendererConfiguration, set: &mut AllocationSet) {
    let [w, h] = settings.frame.size;
    let scalable = settings.ssao.is_some_and(|ao| {
        matches!(
            ao.kernel,
            worldrunner_render_plan::SceneSsaoKernel::Scalable { .. }
        )
    });
    let footprint = settings.ssao.map(|ao| ao.depth_footprint);
    let size = if scalable {
        let [width, height] = footprint
            .expect("scalable settings")
            .rounding
            .half_extent([w, h]);
        [width, height, 1]
    } else {
        [w, h, 1]
    };
    let gather = settings
        .ssao
        .is_some_and(|ao| crate::ssao::receiver::gathers(ao.receiver));
    set.texture(
        "AO intermediates",
        size,
        if scalable {
            wgpu::TextureFormat::Rg16Float
        } else {
            wgpu::TextureFormat::R32Float
        },
        [1, 1],
        (if settings.ssao.is_some_and(|ao| {
            !matches!(
                ao.filter,
                worldrunner_render_plan::SceneSsaoFilter::DepthAwareBox
            )
        }) {
            3
        } else {
            2
        }) - u32::from(gather),
    );
    if gather {
        set.texture(
            "AO receiver visibility and depth",
            size,
            wgpu::TextureFormat::Rg32Float,
            [1, 1],
            1,
        );
    }
    if scalable {
        for extent in footprint.expect("scalable settings").extents([w, h]) {
            set.texture(
                "averaged AO depth",
                [extent[0], extent[1], 1],
                wgpu::TextureFormat::R32Float,
                [1, 1],
                1,
            );
        }
    }
}
fn screen_hierarchy_allocations(settings: &RendererConfiguration, set: &mut AllocationSet) {
    let [w, h] = settings.frame.size;
    let mut size = [w, h];
    let mut level = 0;
    loop {
        set.texture(
            "depth hierarchy",
            [size[0], size[1], 1],
            wgpu::TextureFormat::R32Float,
            [1, 1],
            1,
        );
        if level <= 6
            && settings
                .ssao
                .is_some_and(|ao| ao.kernel == worldrunner_render_plan::SceneSsaoKernel::Spiral)
        {
            set.texture(
                "averaged AO metadata",
                [size[0], size[1], 1],
                wgpu::TextureFormat::Rgba16Float,
                [1, 1],
                1,
            );
        }
        if size.contains(&0) || size == [1, 1] {
            break;
        }
        size = size.map(|side| side.div_ceil(2));
        level += 1;
    }
}
fn reflection_allocations(settings: &RendererConfiguration, set: &mut AllocationSet) {
    let [w, h] = settings.frame.size;
    let replaced = settings.game_passes.stock_replacement().reflections;
    if let Some(ssr) = settings.ssr.filter(|ssr| ssr.enabled && !replaced) {
        set.texture(
            "empty reflection environment",
            [1, 1, 6],
            wgpu::TextureFormat::Rgba16Float,
            [1, 1],
            1,
        );
        set.texture(
            "empty reflection LUT",
            [1, 1, 1],
            wgpu::TextureFormat::Rgba16Float,
            [1, 1],
            1,
        );
        set.texture(
            "forward reflection products",
            [w, h, 1],
            wgpu::TextureFormat::Rgba16Float,
            [1, settings.frame.samples],
            2,
        );
        set.texture(
            "reflection material",
            [w, h, 1],
            wgpu::TextureFormat::Rgba16Float,
            [1, 1],
            1,
        );
        radiance_allocations(settings.frame, &ssr, set);
        reflection_depth_allocations([w, h], crate::ssr::depth_level_count(&ssr, [w, h]), set);
        set.buffer("reflection uniform", 224, 1);
        set.buffer("environment intensity", 16, 1);
        set.buffer("reflection staging", 192, 3);
    }
}

fn radiance_allocations(
    config: FrameConfig,
    ssr: &worldrunner_render_plan::SceneSsr,
    set: &mut AllocationSet,
) {
    let extents = ssr.radiance_extents(config.size);
    if ssr.radiance_pyramid == worldrunner_render_plan::SceneSsrPyramid::Full {
        let [w, h] = crate::ssr::pyramid::storage_extent(config, ssr)
            .expect("validated reflection storage extent");
        let levels = u32::try_from(extents.len()).expect("bounded reflection levels");
        set.texture(
            "reflection radiance",
            [w, h, crate::ssr::pyramid::bank_count(ssr)],
            wgpu::TextureFormat::Rgba16Float,
            [levels, 1],
            1,
        );
        if levels > 1 {
            set.buffer("reflection logical extents", 16, levels - 1);
        }
    } else {
        for size in extents {
            set.texture(
                "reflection radiance",
                [
                    size[0] * config.samples,
                    size[1],
                    crate::ssr::pyramid::bank_count(ssr),
                ],
                wgpu::TextureFormat::Rgba16Float,
                [1, 1],
                1,
            );
        }
    }
}

fn reflection_depth_allocations(mut size: [u32; 2], count: usize, set: &mut AllocationSet) {
    for _ in 0..count {
        set.texture(
            "final reflection depth",
            [size[0], size[1], 1],
            wgpu::TextureFormat::R32Float,
            [1, 1],
            1,
        );
        if size.contains(&0) || size == [1, 1] {
            break;
        }
        size = size.map(|side| side.div_ceil(2));
    }
}

/// Stock renderer whose allocation changes require `reconfigure`.
/// Low-level resize, timing setup and ad-hoc registration are intentionally unavailable; a game's
/// features enter through [`RendererConfiguration::game_passes`], which registers them on every
/// generation.
///
/// ```compile_fail
/// # use worldrunner_render_scene::compositor::ConfiguredFrameRenderer;
/// fn resize(renderer: &mut ConfiguredFrameRenderer, device: &wgpu::Device) {
///     renderer.resize(device, [1024, 1024]);
/// }
/// ```
/// ```compile_fail
/// # use worldrunner_render_scene::compositor::ConfiguredFrameRenderer;
/// fn timing(renderer: &ConfiguredFrameRenderer, device: &wgpu::Device, queue: &wgpu::Queue) {
///     renderer.configure_timing(device, queue, worldrunner_render_post::TimingMode::Required);
/// }
/// ```
/// ```compile_fail
/// # use worldrunner_render_scene::compositor::ConfiguredFrameRenderer;
/// fn register(renderer: &mut ConfiguredFrameRenderer, device: &wgpu::Device,
///             feature: Box<dyn worldrunner_render_post::FrameFeature>) {
///     renderer.register(device, feature);
/// }
/// ```
/// ```compile_fail
/// # use worldrunner_render_scene::compositor::{ConfiguredFrameRenderer, FrameRenderer};
/// fn replace(renderer: &mut ConfiguredFrameRenderer, replacement: FrameRenderer) {
///     fn low_level(renderer: &mut FrameRenderer, replacement: FrameRenderer) {
///         *renderer = replacement;
///     }
///     low_level(renderer, replacement);
/// }
/// ```
pub struct ConfiguredFrameRenderer {
    state: Configuration<FrameRenderer>,
    settings: RendererConfiguration,
    history: ToneMapOutput,
    // Every generation carries the same timer. Only its owner charges the device.
    _timing_reservation: Option<worldrunner_render_gpu::configuration::AllocationReservation>,
}
struct ReplacementPlan {
    allocations: AllocationSet,
    game: Option<std::sync::Arc<super::game::TargetStore>>,
    route: Option<super::RouteHandle>,
    scene: Option<super::game::SceneInstance>,
}

impl ConfiguredFrameRenderer {
    /// `budget` is a fixed [`AllocationBudget`] or a policy that resolves one from the
    /// required bytes.
    pub fn new(
        context: &GpuContext,
        settings: RendererConfiguration,
        budget: impl Into<AllocationBudgetPolicy>,
    ) -> Result<Self, ConfigurationError<PostError>> {
        Self::new_with(context, settings, budget, None, |settings| {
            allocate(context, settings, Carried::default())
        })
    }

    /// Builds the first generation with the deferred route's handle registered before the
    /// game inventory installs. `handle` is the handle over the route slot the resident
    /// scene will plan into, so the generation borrows the route's targets from the start.
    pub fn new_with_route(
        context: &GpuContext,
        settings: RendererConfiguration,
        budget: impl Into<AllocationBudgetPolicy>,
        handle: Option<crate::compositor::RouteHandle>,
        scene: Option<crate::compositor::GameSceneInstance>,
    ) -> Result<Self, ConfigurationError<PostError>> {
        let route = handle.clone();
        Self::new_with(context, settings, budget, route.as_ref(), move |settings| {
            allocate(
                context,
                settings,
                Carried {
                    route: handle,
                    scene: scene.map(|scene| scene.0),
                    ..Carried::default()
                },
            )
        })
    }
    fn new_with(
        context: &GpuContext,
        settings: RendererConfiguration,
        budget: impl Into<AllocationBudgetPolicy>,
        route: Option<&crate::compositor::RouteHandle>,
        allocate: impl FnOnce(&RendererConfiguration) -> Result<FrameRenderer, PostError>,
    ) -> Result<Self, ConfigurationError<PostError>> {
        let budget = budget.into();
        settings
            .validate(context, route)
            .map_err(ConfigurationError::Allocation)?;
        let allocations = settings
            .generation_plan(false, None, route)
            .map_err(ConfigurationError::Allocation)?;
        let timing = settings.timing_ring(context.device().features());
        let limits = context.device().limits();
        let mut startup = allocations.clone();
        if let Some(ring) = &timing {
            startup.extend(ring.clone());
        }
        let required = startup
            .validate(&limits)
            .map_err(ConfigurationError::Invalid)?;
        budget.resolve::<PostError>(required)?;
        let device_required = startup
            .gpu_bytes(&limits)
            .map_err(ConfigurationError::Invalid)?;
        let _guard = context.submission().try_replacement()?;
        context
            .submission()
            .census()
            .admits(
                worldrunner_render_gpu::census::ResourceClass::RenderTarget,
                "renderer generation",
                device_required,
            )
            .map_err(ConfigurationError::Memory)?;
        let renderer = allocate(&settings);
        context.submission().check_device()?;
        let renderer = renderer.map_err(ConfigurationError::Allocation)?;
        let history = history_output(&renderer);
        let mut state =
            Configuration::new(context.submission(), renderer, allocations, &limits, budget)
                .map_err(initial_configuration_error)?
                .counted(
                    worldrunner_render_gpu::census::ResourceClass::RenderTarget,
                    &limits,
                );
        let timing_reservation = timing
            .map(|ring| state.reserve_within_budget::<PostError>(&limits, ring))
            .transpose()?;
        install_game_generation(&state);
        Ok(Self {
            state,
            settings,
            history,
            _timing_reservation: timing_reservation,
        })
    }
    pub fn configuration(&self) -> &RendererConfiguration {
        &self.settings
    }
    pub fn budget(&self) -> AllocationBudget {
        self.state.budget()
    }
    /// Admits independently owned work without replacing targets or temporal history.
    pub fn reserve(
        &mut self,
        context: &GpuContext,
        allocations: AllocationSet,
        pending_policy: Option<AllocationBudgetPolicy>,
    ) -> Result<
        worldrunner_render_gpu::configuration::AllocationReservation,
        ConfigurationError<PostError>,
    > {
        if !self.state.uses_authority(context.submission()) {
            return Err(ConfigurationError::ForeignDevice);
        }
        self.state
            .reserve(&context.device().limits(), allocations, pending_policy)
    }
    /// Admits a resource edit against the budget only; its upload checks the device's capacity.
    pub fn reserve_within_budget(
        &mut self,
        context: &GpuContext,
        allocations: AllocationSet,
    ) -> Result<
        worldrunner_render_gpu::configuration::AllocationReservation,
        ConfigurationError<PostError>,
    > {
        if !self.state.uses_authority(context.submission()) {
            return Err(ConfigurationError::ForeignDevice);
        }
        self.state
            .reserve_within_budget(&context.device().limits(), allocations)
    }
    /// Admits a complete scene upload as one budget request and keeps independently releasable
    /// reservations for the scene, meshes and textures.
    pub fn reserve_resources(
        &mut self,
        context: &GpuContext,
        resources: crate::draw::ResourceAllocations,
        pending_policy: Option<AllocationBudgetPolicy>,
    ) -> Result<crate::draw::ResourceReservations, ConfigurationError<PostError>> {
        if !self.state.uses_authority(context.submission()) {
            return Err(ConfigurationError::ForeignDevice);
        }
        let limits = context.device().limits();
        self.state
            .reserve_each(&limits, resources.into_sets(), pending_policy)
            .map(crate::draw::ResourceReservations::new)
    }

    /// Admits a scene's resident storage together with the `transient` storage its upload needs
    /// beside it. The scheduler retains the descriptors. The census checks the peak here and
    /// counts the actual resources when the upload creates them.
    ///
    /// # Errors
    /// Fails when the allocations are invalid or the device cannot hold all of them at once.
    pub fn reserve_scene(
        &mut self,
        context: &GpuContext,
        transient: AllocationSet,
        prepared: &crate::draw::PreparedScene,
    ) -> Result<
        (
            worldrunner_render_gpu::configuration::AllocationReservation,
            crate::draw::ResourceReservations,
        ),
        ConfigurationError<PostError>,
    > {
        if !self.state.uses_authority(context.submission()) {
            return Err(ConfigurationError::ForeignDevice);
        }
        let mut sets = prepared.resident_allocations().into_sets();
        sets.push(transient);
        let mut admitted = self.state.reserve_each_beside(
            &context.device().limits(),
            sets,
            &prepared.material_uniforms(),
        )?;
        let transient = admitted.pop().ok_or(ConfigurationError::Invalid(
            "missing scene upload reservation",
        ))?;
        Ok((transient, crate::draw::ResourceReservations::new(admitted)))
    }

    /// Admits an edit against the budget only; the upload checks device capacity itself.
    pub fn reserve_resources_within_budget(
        &mut self,
        context: &GpuContext,
        resources: crate::draw::ResourceAllocations,
    ) -> Result<crate::draw::ResourceReservations, ConfigurationError<PostError>> {
        if !self.state.uses_authority(context.submission()) {
            return Err(ConfigurationError::ForeignDevice);
        }
        let limits = context.device().limits();
        self.state
            .reserve_each_within_budget(&limits, resources.into_sets())
            .map(crate::draw::ResourceReservations::new)
    }

    /// Drops frame snapshots that may retain replaced scene resources.
    pub fn empty_scene_lends(&self) {
        self.state.current().empty_replaced_scene_lends();
    }

    /// Complete live target and independently reserved storage.
    pub fn resident_bytes(&self, limits: &wgpu::Limits) -> Result<u64, &'static str> {
        self.state.resident_bytes(limits)
    }
    /// What the stock frame plan cache did, across the renderers this configuration replaced.
    pub fn stock_plan_statistics(&self) -> crate::compositor::StockPlanStatistics {
        self.state.current().stock_plan_statistics()
    }
    /// How much opaque snapshot storage the live generation holds. A renderer with no water,
    /// reflections, depth-tested overlay or game that reads snapshots holds none.
    pub fn snapshot_statistics(&self) -> crate::compositor::SnapshotStatistics {
        self.state.current().snapshot_statistics()
    }
    pub fn generation(&self) -> u64 {
        self.state.generation()
    }
    /// Whether the live renderer accepts this game's edit type.
    pub fn accepts_game_edit(&self, edit: &dyn std::any::Any) -> bool {
        self.state
            .current()
            .game
            .scene
            .as_ref()
            .is_some_and(|scene| scene.edit_type == edit.type_id())
    }
    /// Publishes one checked edit to the live renderer's scene receiver.
    pub fn publish_game_edit(
        &self,
        generation: u64,
        edit: Box<dyn std::any::Any + Send>,
    ) -> Result<(), worldrunner_render_post::FrameError> {
        let scene = self.state.current().game.scene.as_ref().ok_or(
            worldrunner_render_post::FrameError::UnsupportedEffect(
                "no game scene receiver registered",
            ),
        )?;
        (scene.publish)(scene.receiver.as_ref(), generation, edit)
    }
    /// Whether replacement must retain exposure storage from prior effects.
    pub fn has_effect_history(&self) -> bool {
        self.history.has_effect_history()
    }
    pub fn collect(&mut self) {
        self.state.collect();
    }
    pub fn reconfigure(
        &mut self,
        context: &GpuContext,
        settings: RendererConfiguration,
    ) -> Result<(), ConfigurationError<PostError>> {
        self.reconfigure_inner(context, settings, None, Replacement::Retain)
    }
    pub fn reconfigure_guarded(
        &mut self,
        context: &GpuContext,
        settings: RendererConfiguration,
        guard: &worldrunner_render_gpu::submission::ConfigurationGuard,
    ) -> Result<(), ConfigurationError<PostError>> {
        self.reconfigure_inner(context, settings, Some(guard), Replacement::Retain)
    }
    /// Installs a scene's frame configuration under the existing allocation owner.
    /// Scene-owned targets and effect history are never carried across this boundary.
    pub fn replace_scene(
        &mut self,
        context: &GpuContext,
        settings: RendererConfiguration,
        scene: SceneFrameConfiguration,
    ) -> Result<(), ConfigurationError<PostError>> {
        self.reconfigure_inner(context, settings, None, Replacement::NewScene(scene))
    }

    /// Replaces frame settings and installs the scene's environment in the candidate generation.
    /// `None` restores the stock empty bindings. On error the live generation is unchanged.
    pub fn reconfigure_with_environment(
        &mut self,
        context: &GpuContext,
        settings: RendererConfiguration,
        environment: Option<EnvironmentBindings>,
    ) -> Result<(), ConfigurationError<PostError>> {
        self.reconfigure_inner(context, settings, None, Replacement::Rebind(environment))
    }

    fn replacement_plan(
        &self,
        context: &GpuContext,
        settings: &RendererConfiguration,
        replacement: &Replacement,
    ) -> Result<ReplacementPlan, ConfigurationError<PostError>> {
        // Contexts pair one device with one authority; wgpu IDs may repeat across instances.
        if !self.state.uses_authority(context.submission()) {
            return Err(ConfigurationError::ForeignDevice);
        }
        if settings.timing != self.settings.timing {
            return Err(ConfigurationError::Invalid(
                "timing capability is fixed at device setup",
            ));
        }
        let previous = self.state.current();
        if previous.chain.registered_feature_count()
            != usize::from(previous.stock_water().is_some()) + previous.game.features
        {
            return Err(ConfigurationError::Invalid(
                "custom registrations require a custom replacement builder",
            ));
        }
        let game = replacement
            .keeps_scene()
            .then(|| previous.game.store.clone())
            .flatten();
        let scene = match replacement {
            Replacement::NewScene(scene) => scene.scene.clone().map(|scene| scene.0),
            _ => previous.game.scene.clone(),
        };
        // A retained scene keeps the previous generation's route handle, whose slot the
        // scene still plans into. A new scene carries its own handle, prepared before
        // this generation builds.
        let route = match replacement {
            Replacement::NewScene(scene) => scene.route.clone(),
            _ => previous.game.route.clone(),
        };
        settings
            .validate(context, route.as_ref())
            .map_err(ConfigurationError::Allocation)?;
        let allocations = settings
            .generation_plan(
                replacement.keeps_scene() && self.has_effect_history(),
                game.as_deref(),
                route.as_ref(),
            )
            .map_err(ConfigurationError::Allocation)?;
        Ok(ReplacementPlan {
            allocations,
            game,
            route,
            scene,
        })
    }

    fn reconfigure_inner(
        &mut self,
        context: &GpuContext,
        settings: RendererConfiguration,
        guard: Option<&worldrunner_render_gpu::submission::ConfigurationGuard>,
        replacement: Replacement,
    ) -> Result<(), ConfigurationError<PostError>> {
        let ReplacementPlan {
            allocations,
            game,
            route,
            scene,
        } = self.replacement_plan(context, &settings, &replacement)?;
        let previous = self.state.current();
        let carry = replacement
            .keeps_scene()
            .then(|| FrameContinuity::from_renderer(previous));
        let timing = previous.chain.timing_state();
        let history = replacement.keeps_scene().then_some(&self.history);
        let policy = replacement.budget();
        let allocate = || {
            let mut next = allocate(
                context,
                &settings,
                Carried {
                    history,
                    timing: Some(timing),
                    game: game.as_deref(),
                    route,
                    scene,
                },
            )?;
            let scope =
                worldrunner_render_gpu::configuration::AllocationScope::new(context.device());
            if let Some(carry) = carry {
                carry.install(context.device(), &mut next);
            }
            let install = replacement.install(context.device(), &mut next, &settings);
            scope.finish()?;
            install?;
            Ok(next)
        };
        let owned_guard;
        let guard = if let Some(guard) = guard {
            guard
        } else {
            owned_guard = context.submission().try_replacement()?;
            &owned_guard
        };
        self.state.replace_guarded(
            guard,
            &context.device().limits(),
            allocations,
            policy,
            allocate,
        )?;
        install_game_generation(&self.state);
        self.history = history_output(self.state.current());
        self.settings = settings;
        Ok(())
    }
    pub fn select_frame_slot(&mut self, slot: usize) {
        assert!(slot < self.settings.frame_slots, "unconfigured frame slot");
        self.state.current_mut().select_frame_slot(slot);
    }
}
fn initial_configuration_error(
    error: ConfigurationError<std::convert::Infallible>,
) -> ConfigurationError<PostError> {
    match error {
        ConfigurationError::Budget { required, budget } => {
            ConfigurationError::Budget { required, budget }
        }
        ConfigurationError::Invalid(message) => ConfigurationError::Invalid(message),
        ConfigurationError::TextureArrayLayers {
            required,
            available,
        } => ConfigurationError::TextureArrayLayers {
            required,
            available,
        },
        ConfigurationError::ForeignDevice => ConfigurationError::ForeignDevice,
        ConfigurationError::Submission(error) => ConfigurationError::Submission(error),
        ConfigurationError::Memory(refusal) => ConfigurationError::Memory(refusal),
        ConfigurationError::Allocation(never) => match never {},
    }
}

// Only a successful installation gives the factories their generation. Neither another
// configuration on the same queue nor a rejected replacement can change it.
fn install_game_generation(state: &Configuration<FrameRenderer>) {
    for resources in &state.current().game.resources {
        resources.install_generation(state.generation());
    }
}

fn history_output(renderer: &FrameRenderer) -> ToneMapOutput {
    renderer.chain.factory().clone()
}
/// Selects the jitter the settings imply: the default sequence under native TAA, the sequence
/// derived from both extents under reduced temporal reconstruction, none otherwise.
fn install_jitter(
    renderer: &mut FrameRenderer,
    settings: &RendererConfiguration,
) -> Result<(), PostError> {
    renderer.set_projection_jitter(crate::post::jitter(&settings.post, settings.frame)?)
}
#[cfg(test)]
mod test_hooks;
#[cfg(test)]
#[path = "configuration_tests.rs"]
mod tests;
