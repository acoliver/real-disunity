use super::{RenderScene, ViewerError};
use std::borrow::Cow;
use worldrunner_render_scene::shadows::DirectionalShadowSettings;

#[derive(Clone, Debug)]
pub(crate) struct Startup {
    pub(crate) presentation_budget: crate::PresentationBudgetPolicy,
    pub(crate) capture_pool: u64,
    pub(crate) recipes: bool,
    pub(crate) texture_tiers: Option<worldrunner_render_scene::texture::TextureTierPolicy>,
    pub(crate) game: crate::GameRendering,
    pub(super) frames_in_flight: usize,
    pub(super) gpu_timing: bool,
    pub(super) present_mode: wgpu::PresentMode,
    pub(super) desired_maximum_frame_latency: u32,
}
impl From<&crate::ViewerOptions> for Startup {
    fn from(options: &crate::ViewerOptions) -> Self {
        Self {
            presentation_budget: options.presentation_budget,
            capture_pool: 256 * 1024 * 1024,
            recipes: false,
            texture_tiers: options.texture_tiers,
            game: options.game.clone(),
            frames_in_flight: options.frames_in_flight,
            gpu_timing: options.gpu_timing,
            present_mode: options.present_mode,
            desired_maximum_frame_latency: options.desired_maximum_frame_latency,
        }
    }
}
impl From<usize> for Startup {
    fn from(frames_in_flight: usize) -> Self {
        Self {
            presentation_budget: crate::PresentationBudget::default().into(),
            capture_pool: 256 * 1024 * 1024,
            recipes: false,
            texture_tiers: None,
            game: crate::GameRendering::default(),
            frames_in_flight,
            gpu_timing: false,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
        }
    }
}

pub(super) fn reduce_backend_census(
    enabled: wgpu::Backends,
    selected: wgpu::Backend,
    observations: impl IntoIterator<Item = (wgpu::Backend, bool)>,
) -> Result<Vec<wgpu::Backend>, ViewerError> {
    if !enabled.contains(selected.into()) {
        return Err(ViewerError::SelectedBackendDisallowed {
            backend: selected,
            enabled,
        });
    }
    let mut presentable = Vec::new();
    for (backend, supported) in observations {
        if enabled.contains(backend.into()) && supported && !presentable.contains(&backend) {
            presentable.push(backend);
        }
    }
    if !presentable.contains(&selected) {
        return Err(ViewerError::SelectedBackendMissing { backend: selected });
    }
    Ok(presentable)
}

pub(super) struct Resolved<'a> {
    pub scene: Cow<'a, RenderScene>,
    pub shadows: Option<DirectionalShadowSettings>,
    pub profile: crate::FrameProfile,
    pub startup: Startup,
}

impl Resolved<'_> {
    /// The same startup with its own copy of the scene, so it can outlive the host it came from.
    pub(super) fn into_owned(self) -> Resolved<'static> {
        Resolved {
            scene: Cow::Owned(self.scene.into_owned()),
            shadows: self.shadows,
            profile: self.profile,
            startup: self.startup,
        }
    }
}

pub(super) fn resolve_retained(
    host: &mut crate::RetainedHost,
    identity: &crate::AdapterIdentity,
    extent: [u32; 2],
    display: Option<crate::DisplayInfo>,
    census: Option<&[wgpu::Backend]>,
) -> Result<(), ViewerError> {
    host.resolve_initial_content(crate::InitialContext {
        adapter: identity,
        surface_extent: extent,
        display,
        presentable_backends: census,
    })
}

pub(super) fn resolve<'a>(
    host: &'a mut crate::RetainedHost,
    adapter: &wgpu::Adapter,
    surface_extent: [u32; 2],
    display: Option<crate::DisplayInfo>,
    presentable_backends: Option<&[wgpu::Backend]>,
) -> Result<Resolved<'a>, ViewerError> {
    let identity = adapter.get_info().into();
    resolve_retained(
        host,
        &identity,
        surface_extent,
        display,
        presentable_backends,
    )?;
    if let Some(shadows) = host.options.shadows {
        shadows.validate_settings()?;
    }
    let mut startup = Startup::from(&host.options);
    startup.recipes = true;
    startup.capture_pool = host.render.capture_pool;
    Ok(Resolved {
        scene: Cow::Borrowed(host.initial_scene()),
        shadows: host.options.shadows,
        profile: host.options.frame_profile,
        startup,
    })
}
