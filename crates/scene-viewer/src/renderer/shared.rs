//! The instance, surface, device and presentation policy a window starts with: made for the
//! window, or adopted from a device made before it, which another user shares.
use std::sync::Arc;

use winit::{event_loop::OwnedDisplayHandle, window::Window};
use worldrunner_render_gpu::surface::SurfacePolicy;
use worldrunner_render_scene::device::{DeviceError, GpuContext};

use super::{Resolved, required_features, surface_policy, timing};
use crate::ViewerError;

/// A device made before the window, such as one a player's offscreen work also runs on, and the
/// instance it came from. The window's surface is made on that instance.
pub(crate) struct Shared {
    pub instance: wgpu::Instance,
    pub backends: wgpu::Backends,
    pub context: GpuContext,
}

pub(super) type SurfaceContext<'a> = (
    wgpu::Instance,
    wgpu::Surface<'static>,
    GpuContext,
    SurfacePolicy,
    Resolved<'a>,
);

/// The window's start: on `shared` when given, otherwise on an adapter chosen for the window.
pub(super) async fn surface_context<'a>(
    display: OwnedDisplayHandle,
    window: Arc<Window>,
    shared: Option<Shared>,
    resolve: impl FnOnce(
        &crate::AdapterIdentity,
        [u32; 2],
        Option<&[wgpu::Backend]>,
    ) -> Result<Resolved<'a>, ViewerError>,
) -> Result<SurfaceContext<'a>, ViewerError> {
    match shared {
        Some(shared) => adopt(&window, shared, resolve).await,
        None => own(display, window, resolve).await,
    }
}

async fn own<'a>(
    display: OwnedDisplayHandle,
    window: Arc<Window>,
    resolve: impl FnOnce(
        &crate::AdapterIdentity,
        [u32; 2],
        Option<&[wgpu::Backend]>,
    ) -> Result<Resolved<'a>, ViewerError>,
) -> Result<SurfaceContext<'a>, ViewerError> {
    let descriptor = crate::start::window_instance_descriptor(display);
    let backends = descriptor.backends;
    let instance = wgpu::Instance::new(descriptor);
    let surface = instance.create_surface(window.clone())?;
    let size = window.inner_size();
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        })
        .await?;
    let census = backend_census(&instance, backends, &surface, adapter.get_info().backend).await?;
    let identity = crate::AdapterIdentity::from(adapter.get_info());
    let resolved = resolve(&identity, [size.width, size.height], Some(&census))?;
    let capabilities = surface.get_capabilities(&adapter);
    let startup = &resolved.startup;
    let policy = surface_policy(&capabilities, [size.width, size.height], startup)?;
    let context = timing::context(
        adapter,
        identity,
        required_features(&resolved.scene),
        startup.gpu_timing,
    )
    .await?;
    Ok((instance, surface, context, policy, resolved))
}

/// The window on `shared`'s device. Its adapter was chosen before the window existed, so the
/// surface is checked here: an adapter that cannot present to it, or a device without the
/// features the scene needs, is refused by name.
async fn adopt<'a>(
    window: &Arc<Window>,
    shared: Shared,
    resolve: impl FnOnce(
        &crate::AdapterIdentity,
        [u32; 2],
        Option<&[wgpu::Backend]>,
    ) -> Result<Resolved<'a>, ViewerError>,
) -> Result<SurfaceContext<'a>, ViewerError> {
    let Shared {
        instance,
        backends,
        context,
    } = shared;
    let surface = instance.create_surface(window.clone())?;
    let size = window.inner_size();
    let adapter = context.adapter();
    if !adapter.is_surface_supported(&surface) {
        return Err(ViewerError::SharedSurface {
            adapter: adapter.get_info().name,
        });
    }
    let census = backend_census(&instance, backends, &surface, adapter.get_info().backend).await?;
    let capabilities = surface.get_capabilities(adapter);
    let resolved = resolve(
        &context.adapter_identity(),
        [size.width, size.height],
        Some(&census),
    )?;
    let policy = surface_policy(&capabilities, [size.width, size.height], &resolved.startup)?;
    Ok((instance, surface, context, policy, resolved))
}

pub(super) fn validate_scene_device(
    context: &GpuContext,
    scene: &worldrunner_render_plan::RenderScene,
    shadows: Option<worldrunner_render_scene::shadows::DirectionalShadowSettings>,
) -> Result<(), ViewerError> {
    let missing = required_features(scene).difference(context.device().features());
    if !missing.is_empty() {
        return Err(DeviceError::MissingFeatures {
            adapter: context.adapter().get_info().name,
            missing,
        }
        .into());
    }
    if let Some(shadows) = shadows {
        shadows.validate(&context.device().limits())?;
    }
    Ok(())
}

async fn backend_census(
    instance: &wgpu::Instance,
    enabled: wgpu::Backends,
    surface: &wgpu::Surface<'_>,
    selected: wgpu::Backend,
) -> Result<Vec<wgpu::Backend>, ViewerError> {
    let adapters = instance.enumerate_adapters(enabled).await;
    let observations = adapters.into_iter().map(|adapter| {
        let backend = adapter.get_info().backend;
        (backend, adapter.is_surface_supported(surface))
    });
    super::startup::reduce_backend_census(enabled, selected, observations)
}
