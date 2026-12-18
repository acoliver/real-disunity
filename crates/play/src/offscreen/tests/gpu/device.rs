//! Shared GPU and offscreen storage for synthetic frames.

use worldrunner_render_gpu::configuration::{AllocationBudget, AllocationSet, Configuration};
use worldrunner_render_gpu::device::{DeviceRequirements, request_device};
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_program::runtime::{ProgramArena, ProgramRuntime};

use crate::vulkan_setup::VulkanSetup;

pub(in crate::offscreen::tests) struct Gpu {
    pub(in crate::offscreen::tests) device: wgpu::Device,
    pub(in crate::offscreen::tests) authority: SubmissionAuthority,
    pub(in crate::offscreen::tests) runtime: ProgramRuntime,
    pub(in crate::offscreen::tests) arena: ProgramArena,
}

pub(in crate::offscreen::tests) fn gpu() -> Gpu {
    gpu_with_budget(64 << 20)
}

/// A device whose runtime may hold `budget` bytes of storage.
pub(in crate::offscreen::tests) fn gpu_with_budget(budget: u64) -> Gpu {
    let setup = VulkanSetup::acquire();
    let instance = worldrunner_render_gpu::test_support::test_instance();
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("the offscreen tests need a GPU adapter");
    // Block compression and a 32-bit depth format with stencil where offered, as the player asks
    // for them.
    let requirements = DeviceRequirements {
        optional_features: wgpu::Features::TEXTURE_COMPRESSION_BC
            | wgpu::Features::DEPTH32FLOAT_STENCIL8,
        ..DeviceRequirements::default()
    };
    let (device, queue, negotiated) =
        pollster::block_on(request_device(&adapter, &requirements)).unwrap();
    drop(setup);
    let authority = SubmissionAuthority::new(queue);
    let budget = AllocationBudget(budget);
    let mut gpu = on_device(device, authority, budget);
    gpu.runtime
        .set_indirect_draws_supported(negotiated.supports_indirect_draws());
    gpu
}

pub(in crate::offscreen::tests) fn on_device(
    device: wgpu::Device,
    authority: SubmissionAuthority,
    budget: AllocationBudget,
) -> Gpu {
    let runtime = ProgramRuntime::new(device.clone(), authority.clone(), budget);
    let limits = device.limits();
    let mut renderer = Configuration::new(
        &authority,
        (),
        AllocationSet::default(),
        &limits,
        AllocationBudget(1 << 30),
    )
    .unwrap();
    let reservation = renderer
        .reserve::<()>(&limits, ProgramRuntime::arena_allocations(budget.0), None)
        .unwrap();
    let arena = runtime.open_arena(reservation).unwrap();
    Gpu {
        device,
        authority,
        runtime,
        arena,
    }
}
