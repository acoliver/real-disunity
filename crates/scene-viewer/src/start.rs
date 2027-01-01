//! A window start that makes its GPU device before the window exists, so another user, such as
//! a player's offscreen work, can run on the same device and submission order from the start.
//!
//! [`ViewerStart::new`] makes the event loop and the instance on its display. [`ViewerStart::gpu`]
//! gives the [`SharedGpu`] whose [`SharedGpu::device`] makes the device for the viewer's needs
//! combined with the caller's, before the scene loads.
//! [`crate::RetainedHost::run`] then opens the window on that device. Its surface is checked
//! against the adapter when the window exists: an adapter that cannot present to it is refused
//! by name, as is a scene that needs a feature the device lacks.
use winit::event_loop::{EventLoop, OwnedDisplayHandle};
use worldrunner_render_gpu::device::DeviceRequirements;
use worldrunner_render_gpu::submission::SubmissionAuthority;

use crate::app::UserEvent;
use crate::renderer::Shared;
use crate::{ViewerError, ViewerOptions};

pub(crate) fn window_instance_descriptor(display: OwnedDisplayHandle) -> wgpu::InstanceDescriptor {
    let descriptor = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display));
    #[cfg(target_os = "android")]
    let descriptor = {
        let mut descriptor = descriptor;
        descriptor.flags = android_instance_flags(descriptor.flags);
        descriptor
    };
    descriptor.with_env()
}

#[cfg(any(target_os = "android", test))]
fn android_instance_flags(flags: wgpu::InstanceFlags) -> wgpu::InstanceFlags {
    // The Android emulator's Vulkan driver can crash naming objects during device creation.
    // Keep validation enabled and let WGPU_DEBUG=1 opt back into Vulkan debug object names.
    flags.difference(wgpu::InstanceFlags::DEBUG)
}

#[cfg(test)]
mod android_flag_tests {
    #[test]
    fn android_defaults_remove_only_debug() {
        let flags = wgpu::InstanceFlags::all();
        assert_eq!(
            super::android_instance_flags(flags),
            flags - wgpu::InstanceFlags::DEBUG
        );
    }
}

/// The instance, adapter and device a viewer draws on, made before its window or session so
/// another user can share them. [`ViewerStart`] holds one for a window; [`SharedGpu::headless`]
/// makes one for [`crate::RetainedHost::windowless`].
pub struct SharedGpu {
    instance: wgpu::Instance,
    backends: wgpu::Backends,
    adapter: Option<(wgpu::Adapter, crate::AdapterIdentity)>,
    context: Option<worldrunner_render_scene::device::GpuContext>,
}

impl SharedGpu {
    fn on(instance: wgpu::Instance, backends: wgpu::Backends) -> Self {
        Self {
            instance,
            backends,
            adapter: None,
            context: None,
        }
    }

    /// An instance with no display, for a session with no window.
    #[must_use]
    pub fn headless() -> Self {
        let descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        let backends = descriptor.backends;
        Self::on(wgpu::Instance::new(descriptor), backends)
    }

    /// [`Self::headless`] on render-gpu's test instance, which loads no `VK_EXT_debug_utils`.
    /// Parallel test devices crashed inside the Vulkan loader naming objects through that
    /// extension (hub issue 12ae16c68a94), and the production instance loads it in debug builds.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn headless_for_test() -> Self {
        let instance = worldrunner_render_gpu::test_support::test_instance();
        // The backends matter only to a window's presentable-backend census, which a headless
        // instance has no surface for.
        Self::on(instance, wgpu::Backends::PRIMARY)
    }

    /// The adapter the device will be made on. The first call chooses it, without a surface, and
    /// later calls return the same one. No device exists until [`Self::device`], so a caller can
    /// size its requirements to what the adapter offers.
    ///
    /// # Errors
    /// Fails when there is no adapter.
    pub fn adapter(&mut self) -> Result<wgpu::Adapter, ViewerError> {
        self.adapter_with_identity().map(|(adapter, _)| adapter)
    }

    /// Selects the adapter once and keeps its memory reading for device creation and reporting.
    ///
    /// # Errors
    /// Fails when there is no adapter.
    pub fn adapter_with_identity(
        &mut self,
    ) -> Result<(wgpu::Adapter, crate::AdapterIdentity), ViewerError> {
        if self.adapter.is_none() {
            let adapter = pollster::block_on(
                self.instance
                    .request_adapter(&wgpu::RequestAdapterOptions::default()),
            )?;
            let identity = adapter.get_info().into();
            self.adapter = Some((adapter, identity));
        }
        self.adapter.clone().ok_or_else(|| {
            ViewerError::Driver("adapter selection did not produce an adapter".into())
        })
    }

    /// The device, made once for the viewer's needs under `options` combined with `caller`'s, with
    /// its submission authority. A later call returns the same device.
    ///
    /// # Errors
    /// Fails when there is no adapter or it cannot meet either side's required features or limits.
    pub fn device(
        &mut self,
        options: &ViewerOptions,
        caller: &DeviceRequirements,
    ) -> Result<(wgpu::Device, SubmissionAuthority), ViewerError> {
        if self.context.is_none() {
            let (adapter, identity) = self.adapter_with_identity()?;
            self.context = Some(pollster::block_on(
                crate::renderer::timing::shared_context(
                    adapter,
                    identity,
                    options.gpu_timing,
                    caller,
                ),
            )?);
        }
        let context = self.context.as_ref().ok_or_else(|| {
            ViewerError::Driver("device creation did not produce a context".into())
        })?;
        Ok((context.device().clone(), context.submission().clone()))
    }

    /// Capture the already-cached device and authority for a guarded Linux startup. This never
    /// selects an adapter or acquires a device; callers must have called `device` first.
    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub fn windowless_startup_expectation(
        &self,
    ) -> Result<WindowlessStartupExpectation, ViewerError> {
        let context = self.context.as_ref().ok_or_else(|| {
            ViewerError::Driver("startup proof requires an already-cached SharedGpu device".into())
        })?;
        WindowlessStartupExpectation::capture(context.device(), context.submission())
    }

    /// The instance and device, if [`Self::device`] made one.
    pub(crate) fn into_shared(self) -> Option<Shared> {
        let instance = self.instance;
        let backends = self.backends;
        self.context.map(|context| Shared {
            instance,
            backends,
            context,
        })
    }

    #[cfg(all(test, feature = "test-support", target_os = "linux"))]
    pub(crate) fn into_shared_for_windowless_startup(
        self,
        expectation: &WindowlessStartupExpectation,
    ) -> Result<Shared, ViewerError> {
        let context = self.context.as_ref().ok_or_else(|| {
            ViewerError::Driver("startup proof requires an already-cached SharedGpu device".into())
        })?;
        if !expectation.matches(context.device(), context.submission()) {
            return Err(ViewerError::Driver(
                "startup expectation does not match the cached SharedGpu authority".into(),
            ));
        }
        self.into_shared().ok_or_else(|| {
            ViewerError::Driver("cached SharedGpu context disappeared during consumption".into())
        })
    }
}

/// Independently captured identity and serial watermark for one cached `SharedGpu`.
/// It is consumed by guarded initialization and cannot be reused for a later run.
#[cfg(all(test, feature = "test-support", target_os = "linux"))]
pub struct WindowlessStartupExpectation {
    device: wgpu::Device,
    authority: SubmissionAuthority,
    submitted: u64,
    completed: u64,
}

#[cfg(all(test, feature = "test-support", target_os = "linux"))]
impl WindowlessStartupExpectation {
    fn capture(
        device: &wgpu::Device,
        authority: &SubmissionAuthority,
    ) -> Result<Self, ViewerError> {
        authority.check_device().map_err(|error| {
            ViewerError::Driver(format!("startup authority is unhealthy: {error}"))
        })?;
        let submitted = authority.submitted_serial();
        let completed = authority.completed_serial();
        if !authority.is_idle() || submitted != completed || !authority.settled_through(submitted) {
            return Err(ViewerError::Driver(
                "startup proof requires a settled idle submission authority".into(),
            ));
        }
        Ok(Self {
            device: device.clone(),
            authority: authority.clone(),
            submitted,
            completed,
        })
    }

    pub(crate) fn expect_initial_scene_upload(mut self) -> Result<Self, ViewerError> {
        // SceneGpu::finish_upload submits one instance flush, even for an empty scene.
        self.submitted = self.submitted.checked_add(1).ok_or_else(|| {
            ViewerError::Driver("startup scene upload would overflow the submission serial".into())
        })?;
        self.completed = self.submitted;
        Ok(self)
    }

    pub(crate) fn matches(&self, device: &wgpu::Device, authority: &SubmissionAuthority) -> bool {
        device == &self.device
            && authority.same_authority(&self.authority)
            && authority.check_device().is_ok()
            && authority.is_idle()
            && authority.submitted_serial() == self.submitted
            && authority.completed_serial() == self.completed
            && authority.settled_through(self.submitted)
    }
}

/// The event loop a window will run on, and the device made for it ahead of the window.
pub struct ViewerStart {
    pub(crate) event_loop: EventLoop<UserEvent>,
    gpu: SharedGpu,
}

impl ViewerStart {
    /// The event loop and the instance on its display. Call on the main thread, once per
    /// process, for [`crate::RetainedHost::run`].
    ///
    /// # Errors
    /// Fails when the platform has no event loop.
    pub fn new() -> Result<Self, ViewerError> {
        let event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
        let descriptor = window_instance_descriptor(event_loop.owned_display_handle());
        let backends = descriptor.backends;
        let instance = wgpu::Instance::new(descriptor);
        Ok(Self {
            event_loop,
            gpu: SharedGpu::on(instance, backends),
        })
    }

    /// The event loop and GPU instance for an Android native-activity application.
    /// Call on the Android main thread and pass the result to [`crate::RetainedHost::run`].
    ///
    /// # Errors
    /// Fails when the platform cannot create an event loop.
    #[cfg(target_os = "android")]
    pub fn android(
        app: winit::platform::android::activity::AndroidApp,
    ) -> Result<Self, ViewerError> {
        use winit::platform::android::EventLoopBuilderExtAndroid;

        let mut builder = EventLoop::<UserEvent>::with_user_event();
        builder.with_android_app(app);
        let event_loop = builder.build()?;
        let descriptor = window_instance_descriptor(event_loop.owned_display_handle());
        let backends = descriptor.backends;
        let instance = wgpu::Instance::new(descriptor);
        Ok(Self {
            event_loop,
            gpu: SharedGpu::on(instance, backends),
        })
    }

    /// The instance, adapter and device the window will draw on. Make the adapter and the device
    /// through it ([`SharedGpu::adapter`], [`SharedGpu::device`]) before the scene loads, so a
    /// caller can size its requirements to the adapter and share the one device with the viewer.
    /// No surface exists yet, so the adapter is chosen without one.
    pub fn gpu(&mut self) -> &mut SharedGpu {
        &mut self.gpu
    }

    /// The event loop, and the device to open the window on if [`Self::device`] made one.
    pub(crate) fn into_parts(self) -> (EventLoop<UserEvent>, Option<Shared>) {
        (self.event_loop, self.gpu.into_shared())
    }
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
