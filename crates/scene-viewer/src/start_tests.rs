//! The adapter and device a viewer start makes, without a window.
use super::*;
use worldrunner_render_gpu::device::DeviceRequirements;

fn options() -> ViewerOptions {
    crate::tests::options()
}

#[test]
fn the_adapter_is_chosen_once_and_the_device_that_follows_is_made_on_it() {
    let mut gpu = SharedGpu::headless_for_test();
    let first = gpu.adapter().unwrap();
    let again = gpu.adapter().unwrap();
    assert_eq!(first.get_info().name, again.get_info().name);

    // A requirement sized to this adapter's own limits is one only this adapter can meet.
    let caller = DeviceRequirements {
        required_limits: wgpu::Limits {
            max_buffer_size: first.limits().max_buffer_size,
            ..wgpu::Limits::default()
        },
        ..DeviceRequirements::default()
    };
    let (device, authority) = gpu.device(&options(), &caller).unwrap();
    assert_eq!(
        device.limits().max_buffer_size,
        first.limits().max_buffer_size
    );
    let (_, same) = gpu
        .device(&options(), &DeviceRequirements::default())
        .unwrap();
    assert!(
        same.same_authority(&authority),
        "a later call returns the same device"
    );
}

#[test]
fn shared_startup_delivers_the_device_memory_reading_to_the_scene_once() {
    use crate::{AdapterCallback, RetainedHost};
    use std::sync::{Arc, Mutex};
    let observed = Arc::new(Mutex::new(Vec::new()));
    let received = observed.clone();
    let mut options = crate::tests::options();
    options.adapter_callback = Some(AdapterCallback::new(move |identity| {
        received.lock().unwrap().push(identity.clone());
        Ok(None)
    }));
    let mut gpu = crate::SharedGpu::headless_for_test();
    let (adapter, mut identity) = gpu.adapter_with_identity().unwrap();
    // A new probe cannot recover this declared reading.
    identity.memory = Some(crate::AdapterMemory::declared(5 << 30));
    identity.class = crate::AdapterClass::Discrete;
    gpu.adapter = Some((adapter, identity.clone()));
    let (_, authority) = gpu
        .device(&options, &DeviceRequirements::default())
        .unwrap();
    let capacity = Some((5_u64 << 30) - worldrunner_render_gpu::census::HEADROOM_BYTES);
    assert_eq!(authority.census().capacity(), capacity);
    assert_eq!(gpu.adapter_with_identity().unwrap().1, identity);
    let mut host = RetainedHost::new(crate::tests::scene(false), options).unwrap();
    let shared = gpu.into_shared().unwrap();
    assert_eq!(shared.context.adapter_identity(), identity);
    assert!(shared.context.submission().same_authority(&authority));
    let _renderer = pollster::block_on(crate::renderer::Renderer::windowless(
        &mut host,
        Some(shared),
    ))
    .unwrap();
    assert_eq!(observed.lock().unwrap().as_slice(), &[identity]);
    assert_eq!(authority.census().capacity(), capacity);
}
