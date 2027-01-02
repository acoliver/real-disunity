//! Every allocation the runtime makes is admitted against the budget it was given.

use worldrunner_render_gpu::census::ResourceClass;
use worldrunner_render_gpu::configuration::AllocationBudget;
use worldrunner_render_program::error::ProgramError;
use worldrunner_render_program::runtime::TextureShape;
use worldrunner_render_program::unity::runtime::{ProgramRuntime, TargetHandle};

use crate::common::{Gpu, run, submit};

const RGBA8: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// A 4x4 Rgba8 color texture.
const TARGET_BYTES: u64 = 4 * 4 * 4;
/// The copy of that texture: each 16-byte row pads to 256, for four rows.
const TARGET_READBACK_BYTES: u64 = 256 * 4;

fn target(runtime: &mut ProgramRuntime, depth: bool) -> Result<TargetHandle, ProgramError> {
    runtime.create_render_target("budget", [4, 4], RGBA8, depth.then_some(DEPTH))
}

fn over(required: u64, budget: u64) -> ProgramError {
    ProgramError::OverBudget { required, budget }
}

#[test]
fn a_target_over_budget_is_refused_by_name_and_nothing_is_created() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(TARGET_BYTES / 2));
    assert_eq!(
        target(&mut runtime, false).unwrap_err(),
        over(TARGET_BYTES, TARGET_BYTES / 2)
    );
    assert_eq!(runtime.live_bytes(), 0);
    // The refusal reserved nothing, so a texture that fits is still admitted.
    runtime
        .create_texture_2d("small", [2, 2], RGBA8, &[0; 16])
        .unwrap();
    assert_eq!(runtime.live_bytes(), 16);
}

#[test]
fn bytes_an_owner_holds_outside_the_runtime_count_against_its_budget_until_released() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(32));
    let hold = runtime.hold_external("owner", 24).unwrap();
    assert_eq!(runtime.live_bytes(), 24);
    assert_eq!(
        runtime.create_buffer("big", &[0; 12]).unwrap_err(),
        over(36, 32)
    );
    assert_eq!(runtime.hold_external("more", 16).unwrap_err(), over(40, 32));
    assert_eq!(runtime.live_bytes(), 24, "a refusal reserves nothing");
    drop(hold);
    assert_eq!(runtime.live_bytes(), 0);
    runtime.create_buffer("fits", &[0; 12]).unwrap();
}

#[test]
fn an_unknown_census_capacity_still_counts_live_and_reserved_viewer_bytes() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(64));
    runtime.count_viewer();
    let census = gpu.authority.census();
    let _live = census.track_owned(ResourceClass::Texture, "viewer", 12);
    let reservation = census
        .reserve(ResourceClass::ShadowMap, "viewer reservation", 8)
        .unwrap();

    assert_eq!(census.capacity(), None);
    let exact = runtime.hold_external("exact", 44).unwrap();
    assert_eq!(runtime.hold_external("over", 1).unwrap_err(), over(45, 44));
    assert_eq!(runtime.viewer_bytes(), 20);
    assert_eq!(runtime.live_bytes(), 44);

    drop(reservation);
    assert_eq!(runtime.viewer_bytes(), 12);
    let released = runtime.hold_external("released room", 8).unwrap();
    assert_eq!(runtime.live_bytes(), 52);
    drop((released, exact));
}

#[test]
fn reduced_known_capacity_does_not_clip_outside_viewer_bytes() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(64));
    runtime.count_viewer();
    let census = gpu.authority.census();
    census.set_capacity(64);
    let own = runtime.hold_external("own", 8).unwrap();
    let _viewer = census.track_owned(ResourceClass::Texture, "viewer", 40);
    let reservation = census
        .reserve(ResourceClass::ShadowMap, "viewer reservation", 8)
        .unwrap();
    census.set_capacity(16);

    assert_eq!(census.free(), Some(0));
    assert_eq!(runtime.viewer_bytes(), 48);
    assert_eq!(runtime.hold_external("blocked", 1).unwrap_err(), over(9, 0));
    drop(reservation);
    assert_eq!(runtime.viewer_bytes(), 40);
    drop(own);
    assert_eq!(runtime.viewer_bytes(), 40);
}

#[test]
fn bytes_the_shared_census_counts_for_the_viewer_shrink_what_the_runtime_admits() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(64));
    runtime.count_viewer();
    let viewer = gpu
        .authority
        .census()
        .track_owned(ResourceClass::Texture, "viewer", 48);
    assert_eq!(runtime.viewer_bytes(), 48);
    // Twenty bytes fit the budget alone and not the 16 the viewer leaves.
    assert_eq!(
        runtime.create_buffer("big", &[0; 20]).unwrap_err(),
        over(20, 16)
    );
    assert_eq!(runtime.live_bytes(), 0, "a refusal reserves nothing");
    runtime.create_buffer("exact", &[0; 16]).unwrap();
    assert_eq!(
        runtime.create_buffer("more", &[0; 4]).unwrap_err(),
        over(20, 16)
    );
    drop(viewer);
    assert_eq!(runtime.viewer_bytes(), 0);
    runtime.create_buffer("room", &[0; 20]).unwrap();
    assert_eq!(runtime.live_bytes(), 36);
    assert_eq!(runtime.budget(), AllocationBudget(64), "the budget is kept");
}

#[test]
fn a_viewer_larger_than_the_budget_leaves_no_room_and_the_runtime_recovers_when_it_goes() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(32));
    runtime.count_viewer();
    let viewer = gpu
        .authority
        .census()
        .track_owned(ResourceClass::Mesh, "viewer", 100);
    assert_eq!(runtime.hold_external("any", 4).unwrap_err(), over(4, 0));
    drop(viewer);
    runtime.hold_external("any", 4).unwrap();
}

#[test]
fn bytes_counted_in_the_census_and_in_the_ledger_are_subtracted_once() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(64));
    runtime.count_viewer();
    let census = gpu.authority.census();
    let viewer = census.track_owned(ResourceClass::Texture, "viewer", 32);
    // An owner holds its bytes before it creates the resource the census counts.
    let hold = runtime.hold_counted_external("declared", 24).unwrap();
    let declared = census.track_owned(ResourceClass::Texture, "declared", 24);
    assert_eq!(
        runtime.viewer_bytes(),
        32,
        "the declared bytes are the runtime's own"
    );
    // 24 held plus 8 is the 32 the viewer's own bytes leave; it is not 8 less.
    runtime.create_buffer("fits", &[0; 8]).unwrap();
    assert_eq!(
        runtime.create_buffer("big", &[0; 12]).unwrap_err(),
        over(44, 32)
    );
    drop((hold, declared));
    assert_eq!(runtime.live_bytes(), 8);
    // The ledger no longer claims census bytes, so the viewer's 32 are subtracted in full.
    assert_eq!(
        runtime.hold_external("plain", 28).unwrap_err(),
        over(36, 32)
    );
    drop(viewer);
    runtime.hold_external("plain", 28).unwrap();
}

#[test]
fn an_external_hold_the_census_does_not_count_leaves_the_viewer_bytes_alone() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(64));
    runtime.count_viewer();
    let _viewer = gpu
        .authority
        .census()
        .track_owned(ResourceClass::Mesh, "viewer", 16);
    let _hold = runtime.hold_external("owner", 24).unwrap();
    assert_eq!(runtime.viewer_bytes(), 16);
    assert_eq!(runtime.hold_external("more", 28).unwrap_err(), over(52, 48));
}

#[test]
fn a_runtime_with_a_budget_of_its_own_ignores_what_the_census_counts() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(64));
    let _viewer = gpu
        .authority
        .census()
        .track_owned(ResourceClass::Texture, "viewer", 1 << 20);
    assert_eq!(runtime.viewer_bytes(), 0);
    runtime.create_buffer("fits", &[0; 64]).unwrap();
    assert_eq!(
        runtime.create_buffer("big", &[0; 4]).unwrap_err(),
        over(68, 64)
    );
}

#[test]
fn an_external_hold_counts_bytes_no_buffer_could_have() {
    let gpu = Gpu::new();
    let past_buffers = gpu.device.limits().max_buffer_size + 1;
    let runtime = gpu.runtime_with(AllocationBudget(past_buffers + 3));
    // A one-byte-texel texture three texels wide, and a texture larger than any buffer.
    let odd = runtime.hold_external("odd", 3).unwrap();
    let large = runtime.hold_external("large", past_buffers).unwrap();
    assert_eq!(runtime.live_bytes(), past_buffers + 3);
    drop((odd, large));
    assert_eq!(runtime.live_bytes(), 0);
    assert!(
        runtime.hold_external("empty", 0).is_err(),
        "an empty hold is refused"
    );
}

#[test]
fn a_depth_attachment_counts_against_the_budget() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(2 * TARGET_BYTES - 1));
    assert_eq!(
        target(&mut runtime, true).unwrap_err(),
        over(2 * TARGET_BYTES, 2 * TARGET_BYTES - 1)
    );
    let mut exact = gpu.runtime_with(AllocationBudget(2 * TARGET_BYTES));
    target(&mut exact, true).unwrap();
    assert_eq!(exact.live_bytes(), 2 * TARGET_BYTES);
}

#[test]
fn a_buffer_over_budget_is_refused_by_name() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(16));
    // Twenty bytes: buffer copies need a multiple of four, and 20 already is one.
    assert_eq!(
        runtime.create_buffer("big", &[0; 20]).unwrap_err(),
        over(20, 16)
    );
    assert_eq!(runtime.live_bytes(), 0);
    // Three bytes pad to four.
    runtime.create_buffer("small", &[0; 3]).unwrap();
    assert_eq!(runtime.live_bytes(), 4);
}

#[test]
fn a_texture_over_budget_is_refused_before_it_is_uploaded() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(8));
    assert_eq!(
        runtime
            .create_texture_2d("t", [2, 2], RGBA8, &[0; 16])
            .unwrap_err(),
        over(16, 8)
    );
    assert_eq!(runtime.live_bytes(), 0);
}

#[test]
fn releasing_a_resource_admits_the_next_one() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(2 * TARGET_BYTES));
    let first = target(&mut runtime, false).unwrap();
    target(&mut runtime, false).unwrap();
    assert_eq!(
        target(&mut runtime, false).unwrap_err(),
        over(3 * TARGET_BYTES, 2 * TARGET_BYTES)
    );
    assert!(runtime.release_target(first).unwrap());
    target(&mut runtime, false).unwrap();
    assert_eq!(runtime.live_bytes(), 2 * TARGET_BYTES);
    assert!(!runtime.release_target(first).unwrap(), "already released");
}

#[test]
fn bytes_of_a_released_resource_return_once_the_work_that_used_it_has_finished() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(TARGET_BYTES));
    let used = target(&mut runtime, false).unwrap();
    run(&mut runtime, |runtime, encoder| {
        runtime.clear_target(encoder, used, [1.0; 4], 1.0)
    })
    .unwrap();
    assert!(runtime.release_target(used).unwrap());
    gpu.authority.wait_submitted().unwrap();
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    runtime.collect();
    assert_eq!(runtime.live_bytes(), 0);
    target(&mut runtime, false).unwrap();
}

#[test]
fn releasing_while_a_frame_is_being_recorded_is_busy() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime();
    let buffer = runtime.create_buffer("held", &[0; 4]).unwrap();
    let frame = gpu.authority.begin(&gpu.device).unwrap();
    let refusal = runtime.release_buffer(buffer).unwrap_err();
    assert!(
        matches!(
            refusal,
            ProgramError::Busy(refusal)
                if refusal.call() == "with_release"
                    && refusal.location().file().ends_with("budget.rs")
        ),
        "release_buffer should report a busy refusal at this call site"
    );
    drop(frame);
    assert!(runtime.release_buffer(buffer).unwrap());
}

#[test]
fn a_pending_readback_holds_its_staging_bytes_until_it_is_resolved_or_dropped_and_its_frame_completed()
 {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(TARGET_BYTES + TARGET_READBACK_BYTES));
    let handle = target(&mut runtime, false).unwrap();
    let (first, index) = submit(&mut runtime, |runtime, encoder| {
        runtime.read_target(encoder, handle)
    })
    .unwrap();
    assert_eq!(runtime.live_bytes(), TARGET_BYTES + TARGET_READBACK_BYTES);
    let refused = submit(&mut runtime, |runtime, encoder| {
        runtime.read_target(encoder, handle)
    });
    assert_eq!(
        refused.err(),
        Some(over(
            TARGET_BYTES + 2 * TARGET_READBACK_BYTES,
            TARGET_BYTES + TARGET_READBACK_BYTES
        ))
    );
    first.resolve(index).unwrap();
    assert_eq!(runtime.live_bytes(), TARGET_BYTES);

    let (dropped, _) = submit(&mut runtime, |runtime, encoder| {
        runtime.read_target(encoder, handle)
    })
    .unwrap();
    drop(dropped);
    //TheframethatrecordedthecopyholdsthestaginguntiltheGPUhascompletedit.gpu.authority.wait_submitted().unwrap();
    // The frame that recorded the copy holds the staging until the GPU has completed it.
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    assert_eq!(runtime.live_bytes(), TARGET_BYTES);
}

#[test]
fn the_staging_of_a_recorded_write_is_admitted_against_the_budget() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(16));
    let buffer = runtime.create_buffer("full", &[0; 16]).unwrap();
    let refused = submit(&mut runtime, |runtime, encoder| {
        runtime.write_buffer(encoder, buffer, 0, &[1, 2, 3, 4])
    });
    assert_eq!(refused.err(), Some(over(20, 16)));
    assert_eq!(runtime.live_bytes(), 16, "a refused write holds nothing");
}

/// A texture format the budget can size and the device refuses to create, because it was not
/// asked for the feature the format needs.
fn refused_format(gpu: &Gpu) -> wgpu::TextureFormat {
    [
        wgpu::TextureFormat::Bc1RgbaUnorm,
        wgpu::TextureFormat::Etc2Rgb8Unorm,
    ]
    .into_iter()
    .find(|format| !gpu.device.features().contains(format.required_features()))
    .expect("the test device lacks block compression for one of the families")
}

#[test]
fn a_render_target_the_device_rejects_is_an_error_and_holds_nothing() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(1 << 30));
    for depth in [None, Some(DEPTH)] {
        let error = runtime
            .create_render_target("unsupported", [4, 4], refused_format(&gpu), depth)
            .unwrap_err();
        assert!(matches!(error, ProgramError::Gpu(_)), "{error:?}");
        assert_eq!(runtime.live_bytes(), 0, "the reservation is returned");
    }
    // The device is still usable, and the refused bytes are available again.
    target(&mut runtime, true).unwrap();
    assert_eq!(runtime.live_bytes(), 2 * TARGET_BYTES);
}

#[test]
fn an_empty_texture_the_device_rejects_is_an_error_and_holds_nothing() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(1 << 30));
    let shape = TextureShape {
        size: [4, 4],
        layers: 1,
        mips: 1,
        format: refused_format(&gpu),
        storage: false,
        view: wgpu::TextureViewDimension::D2,
    };
    let error = runtime
        .create_empty_texture("unsupported", shape)
        .unwrap_err();
    assert!(matches!(error, ProgramError::Gpu(_)), "{error:?}");
    assert_eq!(runtime.live_bytes(), 0);
    let fits = TextureShape {
        format: RGBA8,
        ..shape
    };
    runtime.create_empty_texture("fits", fits).unwrap();
    assert_eq!(runtime.live_bytes(), TARGET_BYTES);
}

/// What the runtime holds before a device failure: one 16-byte buffer.
const HELD: u64 = 16;

/// An allocation of `bytes` that guards its creation, for each kind the runtime makes.
type Allocate = fn(&mut ProgramRuntime) -> Result<(), ProgramError>;

fn allocations() -> Vec<(&'static str, u64, Allocate)> {
    vec![
        ("buffer", 8, |runtime| {
            runtime.create_buffer("oom", &[0; 8]).map(drop)
        }),
        ("texture", TARGET_BYTES, |runtime| {
            runtime
                .create_texture_2d("oom", [4, 4], RGBA8, &[0; 64])
                .map(drop)
        }),
        ("render target", TARGET_BYTES, |runtime| {
            target(runtime, false).map(drop)
        }),
        ("empty texture", TARGET_BYTES, |runtime| {
            let shape = TextureShape {
                size: [4, 4],
                layers: 1,
                mips: 1,
                format: RGBA8,
                storage: false,
                view: wgpu::TextureViewDimension::D2,
            };
            runtime.create_empty_texture("oom", shape).map(drop)
        }),
        ("storage texture", TARGET_BYTES, |runtime| {
            runtime
                .create_storage_texture(
                    "oom",
                    [4, 4, 1],
                    wgpu::TextureDimension::D2,
                    wgpu::TextureFormat::Rgba8Unorm,
                )
                .map(drop)
        }),
    ]
}

#[test]
fn a_failed_device_allocation_lowers_the_budget_to_what_is_held_and_reports_over_budget() {
    let gpu = Gpu::new();
    for (kind, bytes, allocate) in allocations() {
        let mut runtime = gpu.runtime_with(AllocationBudget(1 << 20));
        runtime.create_buffer("held", &[0; 16]).unwrap();
        runtime.fail_next_allocation();
        assert_eq!(
            allocate(&mut runtime).unwrap_err(),
            over(HELD + bytes, HELD),
            "{kind}"
        );
        assert_eq!(runtime.live_bytes(), HELD, "{kind} stored nothing");
        assert_eq!(runtime.budget(), AllocationBudget(HELD), "{kind}");
        // Nothing fits above what is held, and the refusal is by budget without the device.
        assert_eq!(
            allocate(&mut runtime).unwrap_err(),
            over(HELD + bytes, HELD),
            "{kind} again"
        );
        assert_eq!(runtime.live_bytes(), HELD, "{kind} again stored nothing");
    }
}

#[test]
fn after_a_failed_allocation_what_is_released_makes_room_under_the_lowered_budget() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(1 << 20));
    let first = runtime.create_buffer("first", &[0; 24]).unwrap();
    runtime.create_buffer("second", &[0; 8]).unwrap();
    runtime.fail_next_allocation();
    assert_eq!(
        runtime.create_buffer("big", &[0; 16]).unwrap_err(),
        over(32 + 16, 32)
    );
    assert_eq!(runtime.budget(), AllocationBudget(32));
    assert!(runtime.release_buffer(first).unwrap());
    // 8 held plus 16 fits under 32; 8 plus 28 does not.
    runtime.create_buffer("fits", &[0; 16]).unwrap();
    assert_eq!(
        runtime.create_buffer("too big", &[0; 28]).unwrap_err(),
        over(24 + 28, 32)
    );
    assert_eq!(runtime.budget(), AllocationBudget(32), "it never rises");
}

#[test]
fn a_runtime_holding_nothing_that_fails_an_allocation_refuses_everything_after() {
    let gpu = Gpu::new();
    let mut runtime = gpu.runtime_with(AllocationBudget(4));
    runtime.fail_next_allocation();
    assert_eq!(
        runtime.create_buffer("big", &[0; 4]).unwrap_err(),
        over(4, 0)
    );
    assert_eq!(runtime.budget(), AllocationBudget(0));
    assert_eq!(
        runtime.create_buffer("any", &[0; 4]).unwrap_err(),
        over(4, 0)
    );
}
