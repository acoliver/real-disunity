use super::{Extents, Renderer, ViewerError, device_errors, readiness, required_features, target};
#[cfg(test)]
mod test_hooks;
#[cfg(test)]
use test_hooks::windowless_instance;

impl Renderer {
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(crate) fn windowless_startup_untouched(
        &self,
        expectation: &crate::start::WindowlessStartupExpectation,
    ) -> bool {
        expectation.matches(self.context.device(), self.context.submission())
            && self.check_errors().is_ok()
            && self.execution.flight().is_idle()
            && self.streaming.captures.startup_untouched()
    }

    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(crate) fn windowless_startup_capacity_untouched(&self, flight_capacity: usize) -> bool {
        use worldrunner_render_gpu::flight::AdmissionError;

        if !(1..=3).contains(&flight_capacity) {
            return false;
        }
        let flight = self.execution.flight();
        let mut reservations = Vec::with_capacity(flight_capacity);
        for _ in 0..flight_capacity {
            match flight.try_acquire() {
                Ok(reservation) => reservations.push(reservation),
                Err(_) => return false,
            }
        }
        let exhausted = matches!(flight.try_acquire(), Err(AdmissionError::WouldBlock));
        drop(reservations);
        exhausted && flight.is_idle()
    }

    /// A renderer with no window built on the calling thread, for tests that drive the renderer
    /// directly.
    #[cfg(test)]
    pub(crate) async fn windowless(
        host: &mut crate::RetainedHost,
        shared: Option<super::Shared>,
    ) -> Result<Self, ViewerError> {
        Self::windowless_with_format(host, shared, crate::presentation::COLOR).await
    }

    /// Like [`Self::windowless`], with output standing in for a surface of `format`.
    #[cfg(test)]
    pub(crate) async fn windowless_with_format(
        host: &mut crate::RetainedHost,
        shared: Option<super::Shared>,
        format: wgpu::TextureFormat,
    ) -> Result<Self, ViewerError> {
        let start = WindowlessStart::of(host, shared, format).await?;
        let renderer = Self::build_windowless(start)?;
        host.initial_scene = None;
        Ok(renderer)
    }

    /// Builds the renderer from what main resolved. Everything here may run on the render thread.
    pub(crate) fn build_windowless(start: WindowlessStart) -> Result<Self, ViewerError> {
        let WindowlessStart {
            instance,
            context,
            scene,
            options,
            shadow_policy,
            capture_pool,
            #[cfg(test)]
            memory_override,
            format,
        } = start;
        let scene = &scene;
        let options = &options;
        super::shared::validate_scene_device(&context, scene, options.shadows)?;
        let errors = device_errors(context.device(), context.submission());
        let Some(extents) = Extents::new(
            options.size,
            context.device().limits().max_texture_dimension_2d,
        )?
        else {
            return Err(ViewerError::InvalidOptions(
                "windowless renderer requires a nonzero extent",
            ));
        };
        let (declared, route) = super::environment::Declared::register(&context, &options.game)?;
        let mut presentation = configured_windowless_presentation(
            &context,
            format,
            extents,
            scene,
            options,
            capture_pool,
            route,
        )?;
        let mut streaming = windowless_streaming(
            options,
            shadow_policy,
            #[cfg(test)]
            memory_override,
        );
        let resident = build_windowless_resident(
            &context,
            scene,
            options,
            &mut presentation,
            &mut streaming,
            declared,
        )?;
        let execution = target::Execution::offscreen(
            &context,
            options.size,
            options.frames_in_flight,
            presentation.output_format(),
        )?;
        let renderer = Self::assemble(super::assembly::RendererParts {
            execution,
            #[cfg(all(test, target_os = "linux"))]
            instance,
            context,
            presentation,
            resident,
            viewport: Some(extents.surface),
            errors,
            streaming,
        })?;
        #[cfg(not(all(test, target_os = "linux")))]
        drop(instance);
        Ok(renderer)
    }
    pub(crate) fn set_clock(&mut self, clock: crate::RenderClock) {
        self.clock.select(clock);
    }
}

pub(super) async fn windowless_context(
    host: &mut crate::RetainedHost,
    shared: Option<super::Shared>,
) -> Result<(wgpu::Instance, super::GpuContext), ViewerError> {
    if let Some(shared) = shared {
        return adopt(host, shared);
    }
    let instance = windowless_instance();
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions::default())
        .await?;
    let size = host.options.size;
    let resolved = super::startup::resolve(host, &adapter, size, None, None)?;
    let context = super::timing::context(
        adapter,
        required_features(&resolved.scene),
        resolved.startup.gpu_timing,
    )
    .await?;
    Ok((instance, context))
}

fn windowless_streaming(
    options: &crate::ViewerOptions,
    shadow_policy: Option<crate::CameraShadowPolicy>,
    #[cfg(test)] memory_override: Option<u64>,
) -> readiness::Streaming {
    let mut streaming = readiness::Streaming::with_shadow_policy(
        options.shadows,
        options.frame_profile,
        shadow_policy,
    );
    streaming.tiers.policy = options.texture_tiers;
    #[cfg(test)]
    {
        streaming.tiers.memory_override = memory_override;
    }
    streaming
}

fn build_windowless_resident(
    context: &super::GpuContext,
    scene: &worldrunner_render_plan::RenderScene,
    options: &crate::ViewerOptions,
    presentation: &mut super::Presentation,
    streaming: &mut readiness::Streaming,
    declared: Option<super::environment::Declared>,
) -> Result<super::Resident, ViewerError> {
    super::environment::new_resident(
        context,
        scene,
        options.shadows,
        options.frame_profile,
        presentation,
        &mut streaming.tiers,
        declared,
    )
}

fn configured_windowless_presentation(
    context: &super::GpuContext,
    format: wgpu::TextureFormat,
    extents: Extents,
    scene: &worldrunner_render_plan::RenderScene,
    options: &crate::ViewerOptions,
    capture_pool: u64,
    route: Option<worldrunner_render_scene::compositor::RouteHandle>,
) -> Result<super::Presentation, ViewerError> {
    super::assembly::configured_presentation(
        context,
        format,
        [extents.render, extents.surface],
        options.frame_profile,
        scene.effects(),
        (
            &crate::presentation::PresentationPolicy {
                receiver_gradients: crate::presentation::receiver_reservation(options.shadows),
                budget: options.presentation_budget,
                capture_pool: crate::CapturePoolPolicy::Fixed(capture_pool),
                recipes: true,
                game: options.game.clone(),
            },
            route,
        ),
    )
}

#[cfg(not(test))]
fn windowless_instance() -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env())
}

/// The device a caller made before the session. Its adapter was chosen without the scene, so a
/// feature the scene needs and the device lacks is refused by name, as a window's start does.
fn adopt(
    host: &mut crate::RetainedHost,
    shared: super::Shared,
) -> Result<(wgpu::Instance, super::GpuContext), ViewerError> {
    let super::Shared {
        instance, context, ..
    } = shared;
    let adapter = context.adapter();
    let size = host.options.size;
    super::startup::resolve(host, adapter, size, None, None)?;
    Ok((instance, context))
}

/// What main resolves before a windowless renderer is built: the device, the startup scene and
/// the options the adapter decided. It is `Send`, so the build can run on the render thread.
pub(crate) struct WindowlessStart {
    instance: wgpu::Instance,
    context: super::GpuContext,
    scene: worldrunner_render_plan::RenderScene,
    options: crate::ViewerOptions,
    shadow_policy: Option<crate::CameraShadowPolicy>,
    capture_pool: u64,
    #[cfg(test)]
    memory_override: Option<u64>,
    format: wgpu::TextureFormat,
}

impl WindowlessStart {
    /// Makes or adopts the device and resolves the host's options against its adapter. The host
    /// keeps its startup scene until the renderer is built, so a failed build leaves it in place.
    pub(crate) async fn of(
        host: &mut crate::RetainedHost,
        shared: Option<super::Shared>,
        format: wgpu::TextureFormat,
    ) -> Result<Self, ViewerError> {
        let (instance, context) = windowless_context(host, shared).await?;
        Ok(Self {
            instance,
            context,
            scene: host.initial_scene().clone(),
            options: host.options.clone(),
            shadow_policy: host.render.readiness.shadow_policy,
            capture_pool: host.capture_pool_bytes(),
            #[cfg(test)]
            memory_override: host.texture_tier_memory_override,
            format,
        })
    }
}

const _: () = {
    const fn send<T: Send>() {}
    send::<WindowlessStart>();
};

#[cfg(any(test, feature = "test-support"))]
mod slot_hooks;
