//! Allocation of a complete stock renderer generation.
use super::RendererConfiguration;
use crate::compositor::FrameRenderer;
use crate::compositor::game::SceneInstance;
use crate::compositor::game::TargetPlan;
use crate::device::GpuContext;
use worldrunner_render_gpu::configuration::ConfigurationError;
use worldrunner_render_post::{PostChain, PostError, Resources, ToneMapOutput};

/// What a generation takes over from the one it replaces: the effect history, the timing state
/// and the planned game targets. None of it is changed by building the replacement.
pub(super) struct Carried<'a> {
    pub history: Option<&'a ToneMapOutput>,
    pub timing: Option<worldrunner_render_post::TimingState>,
    pub game: TargetPlan,
    /// The route handle for the scene this generation serves, registered before the game
    /// inventory installs. `None` when the scene has no deferred route.
    pub route: Option<crate::compositor::RouteHandle>,
    pub scene: Option<SceneInstance>,
}

impl Carried<'_> {
    pub(super) fn initial(game: TargetPlan) -> Self {
        Self {
            history: None,
            timing: None,
            game,
            route: None,
            scene: None,
        }
    }
}

pub(super) fn allocate(
    context: &GpuContext,
    settings: &RendererConfiguration,
    carried: Carried<'_>,
) -> Result<FrameRenderer, PostError> {
    let scope = worldrunner_render_gpu::configuration::AllocationScope::new(context.device());
    let result = build(context, settings, carried);
    scope.finish()?;
    result
}

fn build(
    context: &GpuContext,
    settings: &RendererConfiguration,
    carried: Carried<'_>,
) -> Result<FrameRenderer, PostError> {
    let factory = output(context, settings, carried.history)?;
    let mut renderer = new_renderer(context, settings, factory)?;
    finish_renderer(&mut renderer, context, settings, carried)?;
    Ok(renderer)
}

fn output(
    context: &GpuContext,
    settings: &RendererConfiguration,
    history: Option<&ToneMapOutput>,
) -> Result<ToneMapOutput, PostError> {
    ToneMapOutput::new(settings.output_format, settings.exposure, settings.tone_map)?
        .with_retained_effects(
            context.device(),
            context.submission().census(),
            settings.post,
            history,
        )
}

fn new_renderer(
    context: &GpuContext,
    settings: &RendererConfiguration,
    factory: ToneMapOutput,
) -> Result<FrameRenderer, PostError> {
    let device = context.device();
    let metadata = settings.prepass_metadata();
    Ok(FrameRenderer {
        contours: crate::contours::Targets::reserved(settings.contour_ids),
        contour_format: context
            .adapter()
            .get_texture_format_features(crate::contours::FORMAT),
        overlay: super::super::overlay::OverlayStage::default(),
        procedural: super::super::procedural::Stage::default(),
        output_format: settings.output_format,
        plan_cache: parking_lot::RwLock::default(),
        game: crate::compositor::game::Installed::default(),
        game_camera: super::super::FrameCameraHandle::default(),
        game_terrain: super::super::FrameTerrainHandle::default(),
        game_textures: super::super::game::FrameSceneTexturesHandle::default(),
        capture_state: crate::compositor::snapshot_capture::CaptureState::Idle,
        capture_retained: Vec::new(),
        chain: scene_chain(context, settings, factory)?,
        environment_conventions: [None; 2],
        water: None,
        water_state: std::sync::Arc::default(),
        snapshots: None,
        configured_mesh_alpha: Some(settings.mesh_alpha),
        snapshot_ready: std::sync::Arc::default(),
        frame_slot: 0,
        clear_color: settings.clear_color,
        post_requested: settings.post,
        elapsed_seconds: 0.0,
        selected_time: None,
        receiver_gradients: settings.receiver_gradients,
        #[cfg(test)]
        receiver_reference: None,
        animation_time: None,
        frame_delta: 0.0,
        post_time: std::sync::Arc::default(),
        exposure_reset: std::sync::Arc::default(),
        temporal: std::sync::Arc::default(),
        ssao: metadata
            .map(|prepass| prepass.metadata(device, context.submission(), settings.frame.size))
            .transpose()?,
        ssr: None,
        ssao_requested: settings.ssao,
        ssr_requested: settings.ssr,
    })
}

fn scene_chain(
    context: &GpuContext,
    settings: &RendererConfiguration,
    factory: ToneMapOutput,
) -> Result<PostChain<ToneMapOutput>, PostError> {
    let device = context.device();
    PostChain::new(
        device,
        context.submission().census(),
        settings.frame,
        Resources::default(),
        factory,
        super::super::depth_reuse::allocation(
            device.features(),
            settings.frame,
            settings.prepass_metadata().is_some(),
        ),
    )
}

fn finish_renderer(
    renderer: &mut FrameRenderer,
    context: &GpuContext,
    settings: &RendererConfiguration,
    carried: Carried<'_>,
) -> Result<(), PostError> {
    let device = context.device();
    if !settings.game_passes.stock_replacement().reflections {
        renderer.install_reflections(device)?;
    }
    renderer.share_metadata_depth(device);
    install_jitter(renderer, settings)?;
    // The route registers first: the inventory borrows the route's targets only when the
    // handle is on the renderer before it installs.
    renderer.game.route.clone_from(&carried.route);
    renderer.game.scene.clone_from(&carried.scene);
    // The inventory installs first: what its factories draw decides whether the stock water
    // registers.
    settings
        .game_passes
        .install_plan(renderer, context, carried.game)?;
    renderer.install_water_bodies(device, context.submission(), settings.water.clone())?;
    ensure_snapshots(renderer, device, settings);
    restore_timing(renderer, context, settings.timing, carried.timing)?;
    Ok(())
}

fn ensure_snapshots(
    renderer: &mut FrameRenderer,
    device: &wgpu::Device,
    settings: &RendererConfiguration,
) {
    renderer.ensure_snapshots(device, super::snapshots::reservation(settings));
}

fn restore_timing(
    renderer: &mut FrameRenderer,
    context: &GpuContext,
    mode: worldrunner_render_post::TimingMode,
    timing: Option<worldrunner_render_post::TimingState>,
) -> Result<(), PostError> {
    if let Some(timing) = timing {
        renderer.chain.restore_timing(timing);
    } else {
        renderer
            .configure_timing(context.device(), context.submission(), mode)
            .map_err(|error| match error {
                worldrunner_render_post::TimingError::Memory(refusal) => PostError::Memory(refusal),
                error => PostError::Allocation(error.to_string()),
            })?;
    }
    Ok(())
}

/// Selects the jitter the settings imply: the default sequence under native TAA, the sequence
/// derived from both extents under reduced temporal reconstruction, none otherwise.
fn install_jitter(
    renderer: &mut FrameRenderer,
    settings: &RendererConfiguration,
) -> Result<(), PostError> {
    renderer.set_projection_jitter(crate::post::jitter(&settings.post, settings.frame)?)
}

pub(super) fn initial_configuration_error(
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
