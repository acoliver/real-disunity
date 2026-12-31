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

#[test]
fn retiring_arena_preserves_live_storage_beside_viewer_until_release() {
    use worldrunner_render_gpu::configuration::{AllocationSet, Configuration};
    use worldrunner_render_gpu::submission::LeaseError;
    use worldrunner_render_program::unity::runtime::ProgramRuntime;

    const ARENA: u64 = 4096;
    let gpu = Gpu::new();
    let limits = gpu.device.limits();
    let mut renderer = Configuration::new(
        &gpu.authority,
        (),
        AllocationSet::default(),
        &limits,
        AllocationBudget(1 << 20),
    )
    .unwrap();
    let mut runtime = gpu.runtime_with(AllocationBudget(ARENA));
    runtime.count_viewer();
    let census = gpu.authority.census();
    census.set_capacity(64);
    let viewer = census.track_owned(ResourceClass::Texture, "viewer", 48);
    let open = |renderer: &mut Configuration<()>, runtime: &ProgramRuntime| {
        let reservation = renderer
            .reserve_within_budget::<()>(&limits, ProgramRuntime::arena_allocations(ARENA))
            .unwrap();
        runtime.open_arena(reservation).unwrap()
    };

    let mut arena = open(&mut renderer, &runtime);
    let buffer = runtime.create_buffer("live", &[0; 16]).unwrap();
    arena.retire().unwrap();
    assert_eq!(renderer.resident_bytes(&limits).unwrap(), ARENA);
    assert_eq!(census.free(), Some(0));
    assert_eq!(runtime.viewer_bytes(), 48);
    assert_eq!(
        runtime.create_buffer("closed", &[0; 16]).unwrap_err(),
        ProgramError::Lease(LeaseError::Expired),
    );
    assert!(runtime.release_buffer(buffer).unwrap());
    runtime.collect();
    assert_eq!(renderer.resident_bytes(&limits).unwrap(), 0);
    assert_eq!(census.free(), Some(16));

    let mut next = open(&mut renderer, &runtime);
    let retry = runtime.create_buffer("retry", &[0; 16]).unwrap();
    assert_eq!(census.free(), Some(0));
    assert!(runtime.release_buffer(retry).unwrap());
    runtime.collect();
    next.retire().unwrap();
    drop(viewer);
    assert_eq!(renderer.resident_bytes(&limits).unwrap(), 0);
    assert_eq!(census.free(), Some(64));
}
