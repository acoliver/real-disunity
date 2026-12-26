//! Runtime allocations share the authority's device-memory census.

use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_program::error::ProgramError;

use crate::common::Gpu;

#[test]
fn a_runtime_texture_is_counted_until_its_handle_is_released() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(1 << 20));
    runtime.count_viewer();
    let census = gpu.authority.census();
    let before = census.snapshot().get(ResourceClass::Texture);

    let texture = runtime
        .create_empty_texture(
            "runtime census texture",
            worldrunner_render_program::runtime::TextureShape {
                size: [512, 512],
                layers: 1,
                mips: 1,
                format: wgpu::TextureFormat::Rgba8Unorm,
                storage: false,
                view: wgpu::TextureViewDimension::D2,
            },
        )
        .unwrap();
    let bytes = 512 * 512 * 4;
    assert_eq!(
        census.snapshot().get(ResourceClass::Texture),
        before + bytes
    );
    assert!(
        census
            .snapshot()
            .owners()
            .iter()
            .any(|(owner, held)| owner == "runtime census texture" && *held == bytes)
    );

    runtime.release_texture(texture).unwrap();
    runtime.collect();
    assert_eq!(census.snapshot().get(ResourceClass::Texture), before);
}

#[test]
fn one_runtime_reservation_reduces_another_runtimes_census_capacity() {
    let gpu = Gpu::new();
    let census = gpu.authority.census();
    census.set_capacity(20);
    let mut first = gpu.runtime_with(AllocationBudget(20));
    let mut second = gpu.runtime_with(AllocationBudget(20));
    first.count_viewer();
    second.count_viewer();

    first.create_buffer("first runtime", &[0; 12]).unwrap();
    assert_eq!(
        second
            .create_buffer("second runtime", &[0; 12])
            .unwrap_err(),
        ProgramError::OverBudget {
            required: 12,
            budget: 8
        }
    );
}

#[test]
fn a_set_already_declared_in_the_census_is_not_counted_twice() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(64));
    runtime.count_viewer();
    let census = gpu.authority.census();
    let before = census.snapshot().get(ResourceClass::Texture);

    let held = runtime
        .hold_counted_external("declared runtime set", 24)
        .unwrap();
    let declared = census.track_owned(ResourceClass::Texture, "declared runtime set", 24);
    assert_eq!(census.snapshot().get(ResourceClass::Texture), before + 24);
    assert_eq!(
        census
            .snapshot()
            .owners()
            .iter()
            .filter(|(owner, _)| owner == "declared runtime set")
            .map(|(_, bytes)| *bytes)
            .sum::<u64>(),
        24
    );

    drop((held, declared));
    assert_eq!(census.snapshot().get(ResourceClass::Texture), before);
}

#[test]
fn a_runtime_buffer_is_counted_in_the_census_until_it_is_released() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(1 << 20));
    let census = gpu.authority.census();
    let before = census.snapshot().get(ResourceClass::Uniform);
    let handle = runtime.create_buffer("census buffer", &[0u8; 64]).unwrap();
    assert_eq!(census.snapshot().get(ResourceClass::Uniform), before + 64);
    assert!(
        census
            .snapshot()
            .owners()
            .iter()
            .any(|(owner, held)| owner == "census buffer" && *held == 64)
    );
    runtime.release_buffer(handle).unwrap();
    runtime.collect();
    assert_eq!(census.snapshot().get(ResourceClass::Uniform), before);
}

#[test]
fn a_census_below_the_request_refuses_a_runtime_buffer_without_panicking() {
    let gpu = Gpu::new();
    let census = gpu.authority.census();
    census.set_capacity(4);
    let mut runtime = gpu.runtime_with(AllocationBudget(1 << 20));
    runtime.count_viewer();
    let refused = runtime.create_buffer("too big", &[0u8; 64]);
    assert!(matches!(
        refused,
        Err(ProgramError::OverBudget { required: 64, .. })
    ));
    assert_eq!(census.snapshot().total(), 0);
}
