use super::{Extents, capture_allocations, recipe_allocations, setup};
use crate::{RetainedCaptureRecipe, ViewerError, ViewerOptions};
use worldrunner_render_gpu::configuration::{AllocationSet, ConfigurationError};
use worldrunner_render_plan::SceneEffects;
use worldrunner_render_scene::{Viewport, compositor::RendererConfiguration};

/// Capture storage and raster footprint to include in a descriptor-only plan.
#[derive(Clone, Copy, Debug)]
pub enum PresentationCapture<'a> {
    /// Ordinary desktop presentation, without a retained recipe pool.
    Ordinary,
    /// Retained presentation, including the configured shared recipe pool.
    Retained,
    /// Retained recipe execution, including supersampling and native RCAS.
    Recipe(&'a RetainedCaptureRecipe),
}

/// Capture mode and history retained before constructing the planned generation.
#[derive(Clone, Copy, Debug)]
pub struct PresentationPlanning<'a> {
    pub capture: PresentationCapture<'a>,
    /// False at startup; otherwise use `ConfiguredFrameRenderer::has_effect_history`.
    /// History remains present after effects are disabled or a recipe is restored.
    pub retained_effect_history: bool,
}

/// Plans one generation without a device or backing allocations. `size` is the
/// actual physical surface extent; ordinary attachments keep the 4096 bound.
/// Pass effective scene effects and the selected device's features and limits.
/// It has no route, so it also counts game targets that would borrow a deferred route target.
/// The returned inventory excludes other live generations; replacement admission
/// adds those and deduplicates shared storage.
pub fn plan_presentation(
    size: [u32; 2],
    options: &ViewerOptions,
    effects: Option<&SceneEffects>,
    limits: &wgpu::Limits,
    features: wgpu::Features,
    planning: PresentationPlanning<'_>,
) -> Result<AllocationSet, ViewerError> {
    let capture = planning.capture;
    let extents = Extents::new(size, limits.max_texture_dimension_2d)?
        .ok_or(ViewerError::InvalidOptions("cannot plan an empty surface"))?;
    let (mut settings, _) = setup::configuration(
        features,
        super::COLOR,
        extents.render,
        options.frame_profile,
        effects,
    )?;
    options.capture_pool.validate()?;
    if let PresentationCapture::Recipe(recipe) = capture {
        recipe.validate_effects(effects, options.game.passes.stock_replacement())?;
    }
    let policy = super::PresentationPolicy {
        receiver_gradients: crate::presentation::receiver_reservation(options.shadows),
        recipes: !matches!(capture, PresentationCapture::Ordinary),
        presentation_cap_bytes: options.presentation_cap_bytes,
        capture_pool: options.capture_pool.clone(),
        game: options.game.clone(),
    };
    settings.receiver_gradients = policy.receiver_gradients;
    settings.game_passes = policy.game.passes.clone();
    let pool = policy.pool_bytes(&settings)?;
    let capture_size = recipe_settings(
        size,
        &mut settings,
        capture,
        limits,
        &options.capture_pool,
        pool.unwrap_or(0),
    )?
    .unwrap_or(extents.surface);
    settings.additional = additional(capture_size, pool);
    if let PresentationCapture::Recipe(recipe) = capture {
        recipe_readbacks(recipe, &settings, capture_size, limits)?;
    }
    let allocations = settings.allocations_with_history(planning.retained_effect_history);
    allocations
        .validate(limits)
        .map_err(ConfigurationError::Invalid)?;
    Ok(allocations)
}

// Validate each staging buffer separately. The recipe pool already covers their storage.
fn recipe_readbacks(
    recipe: &RetainedCaptureRecipe,
    settings: &RendererConfiguration,
    surface: Viewport,
    limits: &wgpu::Limits,
) -> Result<(), ViewerError> {
    let mut readbacks = AllocationSet::default();
    for &output in recipe.outputs() {
        let (extent, format) = readback_target(output, settings, surface)?;
        let bytes = format
            .block_copy_size(None)
            .ok_or(ViewerError::UnsupportedScene("capture readback format"))?;
        readbacks.readback("recipe readback", extent, bytes, 1);
    }
    let mut limits = limits.clone();
    limits.max_buffer_size = limits
        .max_buffer_size
        .min(crate::renderer::CAPTURE_READBACK_REQUEST_BYTES);
    readbacks
        .validate(&limits)
        .map_err(ConfigurationError::Invalid)?;
    Ok(())
}

fn readback_target(
    output: crate::CaptureOutput,
    settings: &RendererConfiguration,
    surface: Viewport,
) -> Result<([u32; 2], wgpu::TextureFormat), ViewerError> {
    use crate::CaptureOutput;
    let size = settings.frame.size;
    Ok(match output {
        CaptureOutput::Srgb8 => ([surface.width, surface.height], settings.output_format),
        CaptureOutput::LinearHdr => (size, settings.frame.format),
        CaptureOutput::Depth => (size, wgpu::TextureFormat::R32Float),
        CaptureOutput::AmbientOcclusion => {
            let extent = match settings.ssao {
                Some(ao)
                    if matches!(
                        ao.kernel,
                        worldrunner_render_plan::SceneSsaoKernel::Scalable { .. }
                    ) =>
                {
                    ao.depth_footprint.rounding.half_extent(size)
                }
                _ => size,
            };
            (
                extent,
                crate::retained::ao_format_from_settings(settings.ssao),
            )
        }
        CaptureOutput::SsrConfidence | CaptureOutput::SsrConfidenceWater => {
            let ssr = settings
                .ssr
                .ok_or(ViewerError::UnsupportedScene("SSR capture"))?;
            let [width, height] = ssr.radiance_extents(size)[0];
            let width = width
                .checked_mul(settings.frame.samples)
                .ok_or(crate::CaptureRequestError::InvalidRecipe)?;
            ([width, height], wgpu::TextureFormat::Rgba16Float)
        }
        CaptureOutput::Albedo
        | CaptureOutput::SunVisibility
        | CaptureOutput::DirectDiffuse
        | CaptureOutput::AmbientDiffuse
        | CaptureOutput::EnvironmentSpecular
        | CaptureOutput::SunSpecular
        | CaptureOutput::Normals
        | CaptureOutput::Specular => (size, wgpu::TextureFormat::Rgba16Float),
    })
}

fn recipe_settings(
    size: [u32; 2],
    settings: &mut RendererConfiguration,
    capture: PresentationCapture<'_>,
    limits: &wgpu::Limits,
    pool_policy: &crate::CapturePoolPolicy,
    pool: u64,
) -> Result<Option<Viewport>, ViewerError> {
    let PresentationCapture::Recipe(recipe) = capture else {
        return Ok(None);
    };
    let mut recipe = recipe.clone();
    recipe.set_ssao(settings.ssao);
    recipe.frame_samples = settings.frame.samples;
    let extents = crate::capture_pool::CaptureExtents {
        output: size,
        scene: settings.frame.size,
    };
    pool_policy.reservation_bytes(&recipe, extents, pool, 0)?;
    if !recipe.accumulated() {
        return Ok(None);
    }
    let size = recipe
        .render_size(size)
        .map_err(|error| ViewerError::Driver(error.to_string()))?;
    let extents = Extents::new(size, limits.max_texture_dimension_2d)?.ok_or(
        ViewerError::InvalidOptions("cannot plan an empty recipe extent"),
    )?;
    settings.frame.size = size;
    settings.frame.output_size = None;
    settings.post.native_rcas = recipe.native_rcas().or(settings.post.native_rcas);
    Ok(Some(extents.surface))
}

pub(super) fn additional(size: Viewport, pool: Option<u64>) -> AllocationSet {
    let mut allocations = capture_allocations(size);
    if let Some(bytes) = pool {
        allocations.extend(recipe_allocations(bytes));
    }
    allocations
}
