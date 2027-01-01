use super::{GpuContext, Renderer, ViewerError};
use crate::GpuTiming;
use crate::retained::RenderHost;
use worldrunner_render_scene::device::{AdapterIdentity, DeviceRequest};
#[cfg(test)]
mod test_hooks;
#[cfg(test)]
pub(crate) use test_hooks::adapter_timing;

fn memory_census_line(identity: &AdapterIdentity, capacity: u64) -> String {
    // A size the adapter class cannot use is not where the capacity came from.
    let used = identity
        .gpu_usable_memory()
        .filter(|bytes| *bytes > 0)
        .and(identity.memory);
    let source = match used.map(|memory| memory.source) {
        Some(worldrunner_render_gpu::adapter_memory::AdapterMemorySource::LinuxDrm) => "sysfs",
        Some(worldrunner_render_gpu::adapter_memory::AdapterMemorySource::NvidiaSmi) => {
            "nvidia-smi"
        }
        Some(worldrunner_render_gpu::adapter_memory::AdapterMemorySource::MacOS) => "macOS",
        Some(worldrunner_render_gpu::adapter_memory::AdapterMemorySource::Declared) => "declared",
        None => "assumed because unknown",
    };
    format!("GPU memory census: capacity {capacity} bytes ({source})")
}

fn report_memory_census(context: &GpuContext) {
    let identity = context.adapter_identity();
    let capacity = context
        .submission()
        .census()
        .capacity()
        .expect("device creation configures the memory census");
    eprintln!("{}", memory_census_line(&identity, capacity));
}

/// Stock geometry and output stages use pass-level timestamp writes.
pub(crate) fn features() -> wgpu::Features {
    wgpu::Features::TIMESTAMP_QUERY
}

pub(super) async fn context(
    adapter: wgpu::Adapter,
    identity: AdapterIdentity,
    required: wgpu::Features,
    requested: bool,
) -> Result<GpuContext, ViewerError> {
    let timing = if requested && adapter.features().contains(features()) {
        features()
    } else {
        wgpu::Features::empty()
    };
    let context = GpuContext::from_adapter_with_identity(
        adapter,
        &DeviceRequest {
            features: required | timing,
            ..DeviceRequest::default()
        },
        identity,
    )
    .await?;
    report_memory_census(&context);
    Ok(context)
}

/// A device made before the window for the viewer and `caller` together: timestamps when
/// `requested` and offered, as [`context`] makes them, and block compression where offered, since
/// the scene that decides whether it is required is not loaded yet.
pub(crate) async fn shared_context(
    adapter: wgpu::Adapter,
    identity: AdapterIdentity,
    requested: bool,
    caller: &worldrunner_render_gpu::device::DeviceRequirements,
) -> Result<GpuContext, ViewerError> {
    let timing = if requested && adapter.features().contains(features()) {
        features()
    } else {
        wgpu::Features::empty()
    };
    let viewer = worldrunner_render_gpu::device::DeviceRequirements {
        optional_features: wgpu::Features::TEXTURE_COMPRESSION_BC,
        ..worldrunner_render_gpu::device::DeviceRequirements::default()
    };
    let context = GpuContext::from_adapter_with_identity(
        adapter,
        &DeviceRequest {
            features: timing,
            timing: worldrunner_render_post::TimingMode::Disabled,
            shared: viewer.union(caller),
        },
        identity,
    )
    .await?;
    report_memory_census(&context);
    Ok(context)
}

impl Renderer {
    pub(super) fn collect_timing(&self, host: &mut RenderHost) -> Result<(), ViewerError> {
        collect(host, self.context.device().features(), || {
            self.presentation.scheduler.take_timings()
        })
    }
}

/// Hands the host every frame one timer take returns, in the timer's completion order.
fn collect(
    host: &mut RenderHost,
    device: wgpu::Features,
    take: impl FnOnce() -> Result<Vec<crate::FrameTiming>, worldrunner_render_post::TimingError>,
) -> Result<(), ViewerError> {
    if !host.gpu_timing_requested {
        return Ok(());
    }
    let missing = features().difference(device);
    if !missing.is_empty() {
        host.gpu_timing.status = GpuTiming::MissingFeatures(missing);
        return Ok(());
    }
    host.gpu_timing.status = GpuTiming::Enabled;
    host.gpu_timing.deliver(take()?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FrameGpuTiming, FrameTiming, PassEntry, PassId, PassSlot, PassTiming};

    const TIMESTAMP_QUERY_ONLY: wgpu::Features = wgpu::Features::TIMESTAMP_QUERY;

    fn host(requested: bool) -> crate::RetainedHost {
        let mut host = crate::RetainedHost::new(
            crate::renderer::retained_tests::source(),
            crate::tests::options(),
        )
        .unwrap();
        host.options.gpu_timing = requested;
        host.stage_render();
        host
    }

    fn frame(frame_id: u64, duration_ns: Option<f64>) -> FrameTiming {
        FrameTiming {
            frame_id,
            passes: vec![PassTiming {
                pass_id: PassId::Geometry(PassEntry::new(PassSlot::Opaque)),
                duration_ns,
                exclusive_ns: duration_ns,
            }],
        }
    }

    /// The timer returns every frame it completed since its previous take, and the viewer takes
    /// on two paths per loop (event-loop polling and before each frame). The host must keep all
    /// of them until the driver takes them, oldest first, whether two frames completed in one
    /// timer take or in two takes between the driver's.
    #[test]
    fn every_frame_completed_between_driver_takes_reaches_the_host_in_completion_order() {
        let mut host = host(true);
        let timestamps = TIMESTAMP_QUERY_ONLY;
        host.stage_render();
        collect(&mut host.render, timestamps, || {
            Ok(vec![frame(0, Some(1.)), frame(1, Some(2.))])
        })
        .unwrap();
        host.apply_render_effects();
        host.stage_render();
        collect(&mut host.render, timestamps, || {
            Ok(vec![frame(2, Some(3.))])
        })
        .unwrap();
        host.apply_render_effects();
        host.stage_render();
        collect(&mut host.render, timestamps, || {
            Ok(vec![frame(3, Some(4.))])
        })
        .unwrap();
        host.apply_render_effects();
        assert_eq!(host.gpu_timing(), GpuTiming::Enabled);
        assert_eq!(
            host.take_gpu_timings(),
            [(0, 1.), (1, 2.), (2, 3.), (3, 4.)]
                .map(|(id, ns)| FrameGpuTiming::Complete(frame(id, Some(ns))))
        );
        assert!(host.take_gpu_timings().is_empty());
        host.stage_render();
        collect(&mut host.render, timestamps, || {
            Ok(vec![frame(4, Some(5.))])
        })
        .unwrap();
        host.apply_render_effects();
        assert_eq!(
            host.take_gpu_timings()
                .iter()
                .map(FrameGpuTiming::frame_id)
                .collect::<Vec<_>>(),
            [4]
        );
    }

    #[test]
    fn unusable_counter_pairs_are_typed_and_keep_their_place_among_completed_frames() {
        let mut host = host(true);
        let pass_id = PassId::Geometry(PassEntry::new(PassSlot::Opaque));
        host.stage_render();
        collect(&mut host.render, TIMESTAMP_QUERY_ONLY, || {
            Ok(vec![frame(6, Some(1.)), frame(7, None), frame(8, Some(1.))])
        })
        .unwrap();
        host.apply_render_effects();
        assert_eq!(
            host.take_gpu_timings(),
            [
                FrameGpuTiming::Complete(frame(6, Some(1.))),
                FrameGpuTiming::InvalidTimestampPair {
                    frame_id: 7,
                    pass_id,
                },
                FrameGpuTiming::Complete(frame(8, Some(1.))),
            ]
        );
    }

    #[test]
    fn a_driver_that_never_takes_keeps_only_the_newest_bounded_frames() {
        let mut host = host(true);
        let total = u64::try_from(crate::MAX_UNTAKEN_GPU_TIMINGS).unwrap() + 3;
        for id in 0..total {
            host.stage_render();
            collect(&mut host.render, TIMESTAMP_QUERY_ONLY, || {
                Ok(vec![frame(id, Some(1.))])
            })
            .unwrap();
            host.apply_render_effects();
        }
        assert_eq!(
            host.take_gpu_timings()
                .iter()
                .map(FrameGpuTiming::frame_id)
                .collect::<Vec<_>>(),
            (3..total).collect::<Vec<_>>()
        );
    }

    #[test]
    fn missing_features_and_disabled_requests_never_take_from_the_timer() {
        let mut requested = host(true);
        requested.stage_render();
        collect(&mut requested.render, wgpu::Features::empty(), || {
            panic!("a device without timestamps has no timer")
        })
        .unwrap();
        requested.apply_render_effects();
        assert_eq!(
            requested.gpu_timing(),
            GpuTiming::MissingFeatures(wgpu::Features::TIMESTAMP_QUERY)
        );
        assert!(requested.take_gpu_timings().is_empty());
        let mut disabled = host(false);
        disabled.stage_render();
        collect(&mut disabled.render, TIMESTAMP_QUERY_ONLY, || {
            panic!("a disabled request has no timer")
        })
        .unwrap();
        disabled.apply_render_effects();
        assert_eq!(disabled.gpu_timing(), GpuTiming::Disabled);
    }

    #[test]
    fn memory_census_line_names_capacity_and_source() {
        let identity = AdapterIdentity {
            name: "Apple GPU".to_owned(),
            class: worldrunner_render_scene::device::AdapterClass::Integrated,
            backend: wgpu::Backend::Metal,
            memory: Some(worldrunner_render_gpu::adapter_memory::AdapterMemory {
                device_local: 8 << 30,
                host_visible_device_local: None,
                host_mappable: None,
                source: worldrunner_render_gpu::adapter_memory::AdapterMemorySource::MacOS,
            }),
        };
        assert_eq!(
            memory_census_line(&identity, 7_516_192_768),
            "GPU memory census: capacity 7516192768 bytes (macOS)"
        );
        let unknown = AdapterIdentity {
            memory: None,
            ..identity
        };
        assert_eq!(
            memory_census_line(&unknown, 7_516_192_768),
            "GPU memory census: capacity 7516192768 bytes (assumed because unknown)"
        );
        let software = AdapterIdentity {
            class: worldrunner_render_scene::device::AdapterClass::Software,
            memory: Some(worldrunner_render_gpu::adapter_memory::AdapterMemory::declared(4 << 30)),
            ..unknown
        };
        assert_eq!(
            memory_census_line(&software, 7_516_192_768),
            "GPU memory census: capacity 7516192768 bytes (assumed because unknown)"
        );
    }

    #[test]
    fn zero_adapter_memory_is_reported_as_assumed_capacity() {
        let identity = AdapterIdentity {
            name: "unknown-sized GPU".to_owned(),
            class: worldrunner_render_scene::device::AdapterClass::Discrete,
            backend: wgpu::Backend::Vulkan,
            memory: Some(worldrunner_render_gpu::adapter_memory::AdapterMemory::declared(0)),
        };
        let capacity = worldrunner_render_scene::device::memory_census_capacity(&identity).unwrap();
        assert_eq!(
            memory_census_line(&identity, capacity),
            "GPU memory census: capacity 8053063680 bytes (assumed because unknown)"
        );
    }

    #[test]
    fn device_without_timestamp_feature_reports_exact_missing_feature() {
        let mut host = host(false);
        let renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
        assert!(
            !renderer
                .context
                .device()
                .features()
                .contains(wgpu::Features::TIMESTAMP_QUERY)
        );
        host.options.gpu_timing = true;
        host.stage_render();
        renderer.collect_timing(&mut host.render).unwrap();
        let returns = host.render.take_returns();
        host.apply_returns(returns);
        assert_eq!(
            host.gpu_timing(),
            GpuTiming::MissingFeatures(wgpu::Features::TIMESTAMP_QUERY)
        );
    }

    #[test]
    fn disabled_request_does_not_enable_queries_on_the_device_or_renderer() {
        let mut host = host(false);
        let renderer = pollster::block_on(Renderer::windowless(&mut host, None)).unwrap();
        assert!(!renderer.context.device().features().contains(features()));
        assert_eq!(
            renderer.presentation.scheduler.configuration().timing,
            worldrunner_render_post::TimingMode::Disabled
        );
    }
}
