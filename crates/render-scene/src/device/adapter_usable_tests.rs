//! The memory a selected adapter can draw from, by hardware class.
use super::{AdapterClass, AdapterIdentity};
use worldrunner_render_gpu::adapter_memory::{AdapterMemory, AdapterMemorySource};

const GIB: u64 = 1 << 30;

fn identity(class: AdapterClass, memory: Option<AdapterMemory>) -> AdapterIdentity {
    AdapterIdentity {
        name: "fixture".to_owned(),
        class,
        backend: wgpu::Backend::Vulkan,
        memory,
    }
}

fn drm(device_local: u64, gtt: Option<u64>) -> AdapterMemory {
    AdapterMemory {
        device_local,
        host_visible_device_local: Some(device_local),
        host_mappable: gtt,
        source: AdapterMemorySource::LinuxDrm,
    }
}

#[test]
fn a_discrete_adapter_draws_from_its_vram_only() {
    let p2000 = identity(AdapterClass::Discrete, Some(drm(5 * GIB, Some(16 * GIB))));
    assert_eq!(p2000.gpu_usable_memory(), Some(5 * GIB));
}

#[test]
fn an_integrated_adapter_draws_from_its_carve_out_and_the_system_memory_it_maps() {
    // A Radeon 780M: a 2 GiB carve-out and about 30.3 GiB of GTT.
    let apu = identity(
        AdapterClass::Integrated,
        Some(drm(2 * GIB, Some(32_537_665_536))),
    );
    assert_eq!(apu.gpu_usable_memory(), Some(2 * GIB + 32_537_665_536));
}

#[test]
fn macos_integrated_memory_reaches_usable_memory_as_device_local_bytes() {
    let memory = AdapterMemory {
        device_local: 12 * GIB / 3 * 2,
        host_visible_device_local: None,
        host_mappable: None,
        source: AdapterMemorySource::MacOS,
    };
    assert_eq!(
        identity(AdapterClass::Integrated, Some(memory)).gpu_usable_memory(),
        Some(8 * GIB)
    );
}

#[test]
fn an_integrated_adapter_without_a_mappable_size_uses_its_declared_memory() {
    let declared = identity(
        AdapterClass::Integrated,
        Some(AdapterMemory::declared(8 * GIB)),
    );
    assert_eq!(declared.gpu_usable_memory(), Some(8 * GIB));
}

#[test]
fn unknown_memory_or_a_software_adapter_reports_nothing() {
    assert_eq!(
        identity(AdapterClass::Discrete, None).gpu_usable_memory(),
        None
    );
    let lavapipe = identity(AdapterClass::Software, Some(drm(GIB, None)));
    assert_eq!(lavapipe.gpu_usable_memory(), None);
}
