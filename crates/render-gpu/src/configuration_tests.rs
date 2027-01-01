use crate::configuration::*;
use crate::submission::SubmissionAuthority;
use std::cell::Cell;

#[test]
fn volume_storage_halves_the_depth_of_each_level_and_counts_levels_by_the_longest_side() {
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let limits = wgpu::Limits::default();
    // 2x2x8 texels of four bytes: levels of 2x2x8, 1x1x4, 1x1x2 and 1x1x1 hold 32, 4, 2 and 1
    // texels. The longest side is the depth, so four levels are a whole chain.
    let mut chain = AllocationSet::default();
    chain.volume("volume", [2, 2, 8], format, 4);
    assert_eq!(chain.validate(&limits).unwrap(), 39 * 4);
    let mut too_long = AllocationSet::default();
    too_long.volume("volume", [2, 2, 8], format, 5);
    assert!(too_long.validate(&limits).is_err());
    // A volume deeper than the 2D array limit is only held to the limit of 3D extents.
    let deep = limits.max_texture_array_layers + 1;
    let mut tall = AllocationSet::default();
    tall.volume("volume", [1, 1, deep], format, 1);
    assert_eq!(tall.validate(&limits).unwrap(), u64::from(deep) * 4);
    assert!(tall.validate_array_layers::<()>(&limits).is_ok());
    let mut beyond = AllocationSet::default();
    beyond.volume(
        "volume",
        [1, 1, limits.max_texture_dimension_3d + 1],
        format,
        1,
    );
    assert!(beyond.validate(&limits).is_err());
}

#[test]
fn depth_stencil_storage_accounts_for_backend_promotion() {
    for (format, bytes) in [
        (wgpu::TextureFormat::Stencil8, 8),
        (wgpu::TextureFormat::Depth24Plus, 4),
        (wgpu::TextureFormat::Depth24PlusStencil8, 8),
        (wgpu::TextureFormat::Depth32FloatStencil8, 8),
        (wgpu::TextureFormat::Depth16Unorm, 2),
        (wgpu::TextureFormat::Depth32Float, 4),
    ] {
        let mut set = AllocationSet::default();
        set.texture("depth stencil", [8, 4, 2], format, [3, 1], 3);
        // Mip texels: 32 + 8 + 2, two array layers, three allocations.
        assert_eq!(
            set.validate(&wgpu::Limits::default()).unwrap(),
            42 * 2 * 3 * bytes
        );
        let mut msaa = AllocationSet::default();
        msaa.texture("sampled depth stencil", [8, 4, 2], format, [1, 4], 3);
        assert_eq!(
            msaa.validate(&wgpu::Limits::default()).unwrap(),
            32 * 2 * 4 * 3 * bytes
        );
    }
    let mut stencil = AllocationSet::default();
    stencil.texture(
        "stencil",
        [1024, 1024, 1],
        wgpu::TextureFormat::Stencil8,
        [1, 1],
        1,
    );
    assert!(matches!(
        Configuration::new(
            &context().1,
            (),
            stencil,
            &wgpu::Limits::default(),
            AllocationBudget(1024 * 1024)
        ),
        Err(ConfigurationError::Budget {
            required: 8_388_608,
            budget: 1_048_576
        })
    ));
}

fn context() -> (wgpu::Device, SubmissionAuthority) {
    let gpu = crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap();
    (gpu.device, SubmissionAuthority::new(gpu.queue))
}
#[test]
fn derived_budget_tracks_all_live_generations_and_shared_reservations() {
    let (device, authority) = fresh_context();
    let inventory = |size| {
        let mut set = bytes(size);
        set.shared_cpu("host capture pool", 256);
        set
    };
    let policy = AllocationBudgetPolicy::Derived {
        headroom_bytes: 8,
        granularity_bytes: 16,
        cap_bytes: Some(512),
    };
    let mut config =
        Configuration::new(&authority, 1, inventory(16), &device.limits(), policy).unwrap();
    assert_eq!(config.budget(), AllocationBudget(288));
    let flight = authority
        .prepare(&device, |_, _| Ok::<_, ()>(()))
        .unwrap()
        .submit()
        .unwrap();
    config
        .replace(&device.limits(), inventory(24), || Ok::<_, ()>(2))
        .unwrap();
    assert_eq!(config.budget(), AllocationBudget(304));
    config
        .replace(&device.limits(), inventory(28), || Ok::<_, ()>(3))
        .unwrap();
    assert_eq!(config.budget(), AllocationBudget(336));
    assert_eq!(config.resident_bytes(&device.limits()).unwrap(), 324);
    assert!(matches!(
        config.replace(&device.limits(), inventory(256), || Ok::<_, ()>(4)),
        Err(ConfigurationError::Budget {
            required: 580,
            budget: 512
        })
    ));
    assert_eq!(config.budget(), AllocationBudget(336));
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(flight.index().unwrap()),
            timeout: None,
        })
        .unwrap();
    config.collect();
    config
        .replace(&device.limits(), inventory(16), || Ok::<_, ()>(4))
        .unwrap();
    assert_eq!(config.budget(), AllocationBudget(320));
}

fn fresh_context() -> (wgpu::Device, SubmissionAuthority) {
    let (device, queue) = crate::test_support::fresh_device();
    (device, SubmissionAuthority::new(queue))
}

fn bytes(size: u64) -> AllocationSet {
    let mut set = AllocationSet::default();
    set.buffer("target", size, 1);
    set
}
#[test]
fn padded_block_mip_and_slot_accounting() {
    let mut set = AllocationSet::default();
    set.texture(
        "color",
        [5, 3, 2],
        wgpu::TextureFormat::Rgba16Float,
        [1, 1],
        3,
    );
    set.readback("capture", [5, 3], 8, 3);
    set.texture(
        "blocks",
        [8, 8, 1],
        wgpu::TextureFormat::Bc1RgbaUnorm,
        [3, 1],
        1,
    );
    set.cpu("accumulation", 5 * 3 * 16);
    // Color: 5*3*2*8*3. Readback: 256*3*3. BC: (4+1+1)*8.
    assert_eq!(
        set.validate(&wgpu::Limits::default()).unwrap(),
        720 + 2304 + 48 + 240
    );
}
#[test]
fn external_storage_counts_its_bytes_without_the_buffer_rules() {
    let limits = wgpu::Limits::default();
    let mut set = AllocationSet::default();
    set.external("odd texture", 3);
    set.external("past the buffer limit", limits.max_buffer_size + 1);
    assert_eq!(set.validate(&limits).unwrap(), limits.max_buffer_size + 4);
    let mut empty = AllocationSet::default();
    empty.external("empty", 0);
    assert_eq!(empty.validate(&limits), Err("empty external storage"));
}
#[test]
fn rejection_and_allocator_failure_leave_generation_and_output_unchanged() {
    let (device, authority) = context();
    let mut config = Configuration::new(
        &authority,
        7_u32,
        bytes(16),
        &device.limits(),
        AllocationBudget(40),
    )
    .unwrap();
    let called = Cell::new(false);
    let rejected = config.replace(&device.limits(), bytes(28), || {
        called.set(true);
        Ok::<_, &'static str>(9)
    });
    assert!(matches!(
        rejected,
        Err(ConfigurationError::Budget {
            required: 44,
            budget: 40
        })
    ));
    assert!(!called.get());
    assert_eq!((*config.current(), config.generation()), (7, 0));
    let failed = config.replace(&device.limits(), bytes(20), || {
        Err::<u32, _>("injected allocation failure")
    });
    assert!(matches!(
        failed,
        Err(ConfigurationError::Allocation(
            "injected allocation failure"
        ))
    ));
    assert_eq!((*config.current(), config.generation()), (7, 0));
    assert!(authority.is_idle());
}
#[test]
fn replacement_peak_and_retirement_follow_queue_completion() {
    let (device, authority) = fresh_context();
    let mut config = Configuration::new(
        &authority,
        1_u32,
        bytes(16),
        &device.limits(),
        AllocationBudget(64),
    )
    .unwrap();
    let flight = authority
        .prepare(&device, |_, _| Ok::<_, ()>(()))
        .unwrap()
        .submit()
        .unwrap();
    config
        .replace(&device.limits(), bytes(24), || Ok::<_, ()>(2))
        .unwrap();
    assert_eq!(config.retired_count(), 1);
    assert_eq!(config.resident_bytes(&device.limits()).unwrap(), 40);
    assert!(matches!(
        config.replace(&device.limits(), bytes(28), || Ok::<_, ()>(3)),
        Err(ConfigurationError::Budget {
            required: 68,
            budget: 64
        })
    ));
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(flight.index().unwrap()),
            timeout: None,
        })
        .unwrap();
    config.collect();
    assert_eq!(config.retired_count(), 0);
    assert_eq!(config.resident_bytes(&device.limits()).unwrap(), 24);
}
#[test]
fn prepared_work_excludes_replacement_and_limits_precede_allocator() {
    let (device, authority) = context();
    let mut config = Configuration::new(
        &authority,
        1,
        bytes(16),
        &device.limits(),
        AllocationBudget(128),
    )
    .unwrap();
    let prepared = authority.prepare(&device, |_, _| Ok::<_, ()>(())).unwrap();
    assert!(matches!(
        config.replace(&device.limits(), bytes(16), || Ok::<_, ()>(2)),
        Err(ConfigurationError::Submission(_))
    ));
    prepared.cancel();
    let mut invalid = AllocationSet::default();
    invalid.readback("oversize", [u32::MAX, u32::MAX], 16, 1);
    assert!(matches!(
        config.replace(&device.limits(), invalid, || -> Result<i32, ()> {
            panic!("must not allocate")
        }),
        Err(ConfigurationError::Invalid(_))
    ));
}

#[test]
fn retained_arrays_buffers_and_cpu_reservations_are_counted_once_at_peak() {
    let (device, authority) = context();
    let mut retained = AllocationSet::default();
    retained.shared_texture(
        "resident arrays",
        [8, 8, 4],
        wgpu::TextureFormat::Rgba8Unorm,
        [1, 1],
        2,
    );
    retained.shared_buffer("history", 16, 1);
    retained.shared_cpu("recipe pool", 256 * 1024 * 1024);
    let mut initial = retained.clone();
    initial.buffer("targets", 16, 1);
    let mut config = Configuration::new(
        &authority,
        1,
        initial,
        &device.limits(),
        AllocationBudget(256 * 1024 * 1024 + 2096),
    )
    .unwrap();
    let mut replacement = retained;
    replacement.buffer("targets", 16, 1);
    config
        .replace(&device.limits(), replacement, || Ok::<_, ()>(2))
        .unwrap();
    assert_eq!(
        config.resident_bytes(&device.limits()).unwrap(),
        256 * 1024 * 1024 + 2048 + 16 + 16
    );
}

#[test]
fn a_reservation_reports_the_descriptor_bytes_it_holds() {
    let (device, authority) = context();
    let mut config = Configuration::new(
        &authority,
        1,
        bytes(16),
        &device.limits(),
        AllocationBudget(1024),
    )
    .unwrap();
    let mut arena = AllocationSet::default();
    arena.shared_buffer("arena", 512, 1);
    let reservation = config.reserve::<()>(&device.limits(), arena, None).unwrap();
    assert_eq!(reservation.bytes(&device.limits()), Ok(512));
    let mut large = AllocationSet::default();
    large.buffer("too large", 1024, 1);
    assert!(matches!(
        config.reserve::<()>(&device.limits(), large, None),
        Err(ConfigurationError::Budget { .. })
    ));
}

#[test]
fn sets_reserved_together_release_separately_and_are_refused_as_one() {
    let (device, authority) = context();
    let limits = device.limits();
    let mut config =
        Configuration::new(&authority, 1, bytes(16), &limits, AllocationBudget(1024)).unwrap();
    let mut held = config
        .reserve_each::<()>(&limits, vec![bytes(512), bytes(256)], None)
        .unwrap();
    assert_eq!(config.resident_bytes(&limits).unwrap(), 16 + 512 + 256);
    drop(held.remove(0));
    assert_eq!(config.resident_bytes(&limits).unwrap(), 16 + 256);
    // Either set fits alone, but the two together do not.
    assert!(matches!(
        config.reserve_each::<()>(&limits, vec![bytes(512), bytes(512)], None),
        Err(ConfigurationError::Budget { .. })
    ));
    assert_eq!(config.resident_bytes(&limits).unwrap(), 16 + 256);
}

#[test]
fn a_counted_configuration_counts_gpu_generations_until_they_retire() {
    use crate::census::ResourceClass;
    let (device, authority) = fresh_context();
    let census = authority.census().clone();
    let mut first = bytes(16);
    first.cpu("host copy", 1000);
    let mut config = Configuration::new(
        &authority,
        1_u32,
        first,
        &device.limits(),
        AllocationBudget(4096),
    )
    .unwrap()
    .counted(ResourceClass::RenderTarget, &device.limits());
    // The CPU entry counts toward admission but not toward resident GPU memory.
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 16);
    let flight = authority
        .prepare(&device, |_, _| Ok::<_, ()>(()))
        .unwrap()
        .submit()
        .unwrap();
    config
        .replace(&device.limits(), bytes(24), || Ok::<_, ()>(2))
        .unwrap();
    // The old generation stays counted until the queue passes its last submission.
    assert_eq!(config.retired_count(), 1);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 40);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(flight.index().unwrap()),
            timeout: None,
        })
        .unwrap();
    config.collect();
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 24);
    drop(config);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 0);
}

#[test]
fn an_uncounted_configuration_leaves_the_census_alone() {
    let (device, authority) = fresh_context();
    let config = Configuration::new(
        &authority,
        (),
        bytes(16),
        &device.limits(),
        AllocationBudget(64),
    )
    .unwrap();
    assert_eq!(authority.census().snapshot().total(), 0);
    drop(config);
}

/// A retired generation's frame is complete on the GPU, but a held poller has not run its
/// completion bookkeeping (hub issue 4d2b47c55165). Its bytes still count, so the next
/// replacement fails the budget; collecting settled waits for the bookkeeping and frees them.
#[test]
fn collecting_settled_frees_a_generation_whose_bookkeeping_a_held_poller_holds() {
    let (device, authority) = fresh_context();
    let mut config = Configuration::new(
        &authority,
        1_u32,
        bytes(16),
        &device.limits(),
        AllocationBudget(40),
    )
    .unwrap();
    let _flight = authority
        .prepare(&device, |_, _| Ok::<_, ()>(()))
        .unwrap()
        .submit()
        .unwrap();
    config
        .replace(&device.limits(), bytes(16), || Ok::<_, ()>(2))
        .unwrap();
    authority.wait_submitted().unwrap();
    let held = crate::test_support::HeldPoller::start(&device);
    assert!(
        matches!(
            config.replace(&device.limits(), bytes(16), || Ok::<_, ()>(3)),
            Err(ConfigurationError::Budget { .. })
        ),
        "the retired generation still counts before its completion is recorded"
    );
    let releaser = held.release_after(std::time::Duration::from_millis(200));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    config.collect_settled(&device, deadline).unwrap();
    assert_eq!(config.retired_count(), 0);
    config
        .replace(&device.limits(), bytes(16), || Ok::<_, ()>(3))
        .expect("the freed generation no longer counts");
    releaser.join().unwrap();
    held.join();
}

#[test]
fn a_kept_backing_counts_once_and_a_replaced_backing_counts_beside_it_until_it_retires() {
    let (device, authority) = fresh_context();
    let limits = device.limits();
    let backing = |id: u64| {
        let mut set = AllocationSet::default();
        set.backing_texture(
            "history",
            id,
            [8, 8, 1],
            wgpu::TextureFormat::Rgba8Unorm,
            [1, 1],
        );
        set.buffer("targets", 16, 1);
        set
    };
    let mut config =
        Configuration::new(&authority, 1, backing(0), &limits, AllocationBudget(800)).unwrap();
    let flight = authority
        .prepare(&device, |_, _| Ok::<_, ()>(()))
        .unwrap()
        .submit()
        .unwrap();
    // The kept backing is one storage in both generations; each generation has its own buffer.
    config
        .replace(&limits, backing(0), || Ok::<_, ()>(2))
        .unwrap();
    assert_eq!(config.resident_bytes(&limits).unwrap(), 256 + 16 + 16);
    // A different backing under the same name, at the same size, is further storage.
    config
        .replace(&limits, backing(1), || Ok::<_, ()>(3))
        .unwrap();
    assert_eq!(config.resident_bytes(&limits).unwrap(), 256 + 256 + 3 * 16);
    // A third distinct backing does not fit beside the two that are still live.
    assert!(matches!(
        config.replace(&limits, backing(2), || -> Result<i32, ()> {
            panic!("must not allocate")
        }),
        Err(ConfigurationError::Budget { .. })
    ));
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(flight.index().unwrap()),
            timeout: None,
        })
        .unwrap();
    config.collect();
    assert_eq!(config.resident_bytes(&limits).unwrap(), 256 + 16);
}

/// A new generation is built while the old one still holds its storage, so the device must hold
/// both; a replacement it cannot hold is refused by name before its allocator runs.
#[test]
fn a_replacement_the_device_cannot_hold_is_refused_before_it_is_allocated() {
    use crate::census::ResourceClass;
    let (device, authority) = fresh_context();
    let census = authority.census().clone();
    let mut config = Configuration::new(
        &authority,
        1_u32,
        bytes(16),
        &device.limits(),
        AllocationBudget(1 << 20),
    )
    .unwrap()
    .counted(ResourceClass::RenderTarget, &device.limits());
    census.set_capacity(16 + 32);
    let mut allocated = false;
    let refused = config.replace(&device.limits(), bytes(48), || {
        allocated = true;
        Ok::<_, ()>(2)
    });
    assert!(!allocated);
    assert!(
        matches!(&refused, Err(ConfigurationError::Memory(refusal))
            if refusal.owner == "renderer generation" && refusal.bytes == 48 && refusal.free == 32),
        "{refused:?}"
    );
    assert_eq!(*config.current(), 1);
    config
        .replace(&device.limits(), bytes(32), || Ok::<_, ()>(2))
        .unwrap();
    // The reservation is gone once the generation is counted, and the old generation, which
    // no frame used, retired at once.
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 32);
    assert_eq!(census.free(), Some(16));
}

/// Upload staging is transient and every upload needs it, so a full card counts it without
/// refusing it: the capacity's headroom is what it draws on.
#[test]
fn upload_staging_is_counted_but_never_refused() {
    use crate::census::{HEADROOM_BYTES, ResourceClass};
    let (device, authority) = fresh_context();
    let census = authority.census().clone();
    census.set_device_local(HEADROOM_BYTES);
    assert_eq!(census.free(), Some(0));
    let frame = authority
        .prepare(&device, |_, transaction| {
            transaction.stage_upload(&device, &[7; 256]);
            Ok::<_, ()>(())
        })
        .unwrap();
    assert_eq!(census.snapshot().get(ResourceClass::Staging), 256 * 1024);
    assert_eq!(
        census.snapshot().owners(),
        &[("frame upload staging".to_owned(), 256 * 1024)]
    );
    frame.cancel();
    let frame = authority
        .prepare(&device, |_, transaction| {
            transaction.stage_upload(&device, &[7; 256]);
            Ok::<_, ()>(())
        })
        .unwrap();
    assert_eq!(authority.upload_staging().chunks_created, 1);
    frame.cancel();
}

#[test]
fn a_budget_refuses_while_the_device_memory_is_unknown() {
    let (device, authority) = fresh_context();
    assert_eq!(authority.census().capacity(), None);
    let limits = device.limits();
    let mut config =
        Configuration::new(&authority, 1_u32, bytes(16), &limits, AllocationBudget(64)).unwrap();
    let whole = config.reserve::<()>(&limits, bytes(64), None);
    let edit = config.reserve_within_budget::<()>(&limits, bytes(64));
    for refused in [whole, edit] {
        assert!(
            matches!(
                refused,
                Err(ConfigurationError::Budget {
                    required: 80,
                    budget: 64
                })
            ),
            "{refused:?}"
        );
    }
    assert_eq!(config.resident_bytes(&limits), Ok(16));
}

#[test]
fn only_a_full_reservation_checks_a_device_smaller_than_the_budget() {
    let (device, authority) = fresh_context();
    let limits = device.limits();
    let mut config = Configuration::new(
        &authority,
        1_u32,
        bytes(16),
        &limits,
        AllocationBudget(4096),
    )
    .unwrap();
    authority.census().set_capacity(32);
    let refused = config.reserve::<()>(&limits, bytes(64), None);
    assert!(
        matches!(&refused, Err(ConfigurationError::Memory(refusal)) if refusal.bytes == 64),
        "{refused:?}"
    );
    assert_eq!(config.resident_bytes(&limits), Ok(16));
    // An edit's upload checks the device itself.
    let held = config
        .reserve_within_budget::<()>(&limits, bytes(64))
        .unwrap();
    assert_eq!(config.resident_bytes(&limits), Ok(80));
    drop(held);
    assert_eq!(config.resident_bytes(&limits), Ok(16));
}

#[test]
fn device_admits_the_whole_upload_but_edit_reservations_only_check_the_cap() {
    let (device, authority) = fresh_context();
    let limits = device.limits();
    let mut config =
        Configuration::new(&authority, 1, bytes(16), &limits, AllocationBudget(128)).unwrap();
    authority.census().set_capacity(48);
    let sets = || vec![bytes(32), bytes(32)];
    assert!(matches!(config.reserve_each::<()>(&limits, sets(), None),
        Err(ConfigurationError::Memory(refusal)) if refusal.bytes == 64));
    assert_eq!(config.resident_bytes(&limits), Ok(16));
    let held = config
        .reserve_each_within_budget::<()>(&limits, sets())
        .unwrap();
    assert_eq!(config.resident_bytes(&limits), Ok(80));
    assert!(matches!(
        config.reserve_each_within_budget::<()>(&limits, sets()),
        Err(ConfigurationError::Budget {
            required: 144,
            budget: 128
        })
    ));
    drop(held);
    assert_eq!(config.resident_bytes(&limits), Ok(16));
}

#[test]
fn unreserved_storage_needs_device_room_but_no_budget_or_reservation() {
    let (device, authority) = fresh_context();
    let limits = device.limits();
    let mut config =
        Configuration::new(&authority, 1, bytes(16), &limits, AllocationBudget(80)).unwrap();
    let sets = || vec![bytes(32), bytes(32)];
    authority.census().set_capacity(95);
    assert!(matches!(
        config.reserve_each_beside::<()>(&limits, sets(), &bytes(32)),
        Err(ConfigurationError::Memory(refusal)) if (refusal.bytes, refusal.free) == (96, 95)
    ));
    assert_eq!(config.resident_bytes(&limits), Ok(16));
    authority.census().set_capacity(96);
    let held = config
        .reserve_each_beside::<()>(&limits, sets(), &bytes(32))
        .unwrap();
    assert_eq!(held.len(), 2);
    assert_eq!(config.resident_bytes(&limits), Ok(80));
    drop(held);
    assert_eq!(config.resident_bytes(&limits), Ok(16));
}

#[test]
fn storage_counted_at_creation_is_admitted_with_its_generation_but_counted_once() {
    use crate::census::ResourceClass;
    let (device, authority) = fresh_context();
    let limits = device.limits();
    let census = authority.census().clone();
    let inventory = || {
        let mut set = bytes(16);
        set.extend(bytes(32).counted_at_creation());
        set
    };
    let target = || census.track_owned(ResourceClass::RenderTarget, "target", 32);
    let mut config = Configuration::new(
        &authority,
        target(),
        inventory(),
        &limits,
        AllocationBudget(1 << 20),
    )
    .unwrap()
    .counted(ResourceClass::RenderTarget, &limits);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 48);
    assert_eq!(config.resident_bytes(&limits), Ok(48));
    census.set_capacity(48 + 47);
    let refused = config.replace(&limits, inventory(), || -> Result<_, ()> {
        panic!("must not allocate")
    });
    assert!(
        matches!(&refused, Err(ConfigurationError::Memory(refusal))
            if (refusal.bytes, refusal.free) == (48, 47)),
        "{refused:?}"
    );
    census.set_capacity(48 + 48);
    let mut free = None;
    config
        .replace(&limits, inventory(), || {
            free = census.free();
            Ok::<_, ()>(target())
        })
        .unwrap();
    assert_eq!(free, Some(32), "room for what the allocator charges itself");
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 48);
}

#[test]
fn only_a_kept_backing_is_left_out_of_admission() {
    use crate::census::ResourceClass;
    let (device, authority) = fresh_context();
    let limits = device.limits();
    let census = authority.census().clone();
    let inventory = |backing| {
        let mut charged = AllocationSet::default();
        charged.shared_buffer("exposure", 32, 1);
        charged.backing_texture(
            "target",
            backing,
            [2, 2, 1],
            wgpu::TextureFormat::Rgba8Unorm,
            [1, 1],
        );
        let mut set = bytes(16);
        set.extend(charged.counted_at_creation());
        set
    };
    let mut config = Configuration::new(
        &authority,
        census.track_owned(ResourceClass::RenderTarget, "charged", 48),
        inventory(1),
        &limits,
        AllocationBudget(1 << 20),
    )
    .unwrap()
    .counted(ResourceClass::RenderTarget, &limits);
    assert_eq!(census.snapshot().get(ResourceClass::RenderTarget), 64);
    census.set_capacity(64);
    // The unidentified shared buffer may be new storage, so only the kept texture is left out.
    for (backing, required) in [(1, 48), (2, 64)] {
        let refused = config.replace(&limits, inventory(backing), || -> Result<_, ()> {
            panic!("must not allocate")
        });
        assert!(
            matches!(&refused, Err(ConfigurationError::Memory(refusal))
                if (refusal.bytes, refusal.free) == (required, 0)),
            "backing {backing}: {refused:?}"
        );
    }
}
