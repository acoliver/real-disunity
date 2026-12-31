//! The census as one device-memory ledger: every allocation is admitted against what the device
//! can hold, before it is created, and a refusal names who asked.
use super::{HEADROOM_BYTES, MemoryCensus, MemoryRefusal, ResourceClass};

const GIB: u64 = 1 << 30;

fn device() -> wgpu::Device {
    crate::test_support::TestGpu::shared(&crate::device::DeviceRequirements::default())
        .unwrap()
        .device
}

/// A census for a device of `device_local` bytes.
fn ledger(device_local: u64) -> MemoryCensus {
    let census = MemoryCensus::new();
    census.set_device_local(device_local);
    census
}

fn texture(side: u32) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some("probe"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    }
}

#[test]
fn capacity_is_device_memory_less_the_driver_headroom() {
    let census = ledger(5 * GIB);
    assert_eq!(census.capacity(), Some(5 * GIB - HEADROOM_BYTES));
    assert_eq!(census.free(), Some(5 * GIB - HEADROOM_BYTES));
    assert_eq!(MemoryCensus::new().capacity(), None);
    // A host that knows the card when the adapter does not states it.
    let stated = MemoryCensus::new();
    stated.set_capacity(2 * GIB);
    assert_eq!(stated.capacity(), Some(2 * GIB));
}

#[test]
fn a_reservation_holds_planned_bytes_and_a_refusal_names_its_owner() {
    let census = ledger(HEADROOM_BYTES + 3 * GIB);
    let shadows = census
        .reserve(
            ResourceClass::ShadowMap,
            "directional shadow depth",
            2 * GIB,
        )
        .unwrap();
    assert_eq!(census.free(), Some(GIB));
    let refused = census
        .reserve(
            ResourceClass::TerrainPage,
            "stranded original terrain",
            2 * GIB,
        )
        .unwrap_err();
    assert_eq!(
        refused,
        MemoryRefusal {
            owner: "stranded original terrain".into(),
            class: ResourceClass::TerrainPage,
            bytes: 2 * GIB,
            free: GIB,
            cause: None,
        }
    );
    assert!(refused.to_string().contains("stranded original terrain"));
    drop(shadows);
    assert_eq!(census.free(), Some(3 * GIB));
}

#[test]
fn a_texture_is_admitted_before_it_is_created() {
    let device = device();
    let census = ledger(HEADROOM_BYTES + 1024 * 1024);
    let refused = census
        .create_texture(&device, "materials", ResourceClass::Texture, &texture(1024))
        .unwrap_err();
    assert_eq!(
        (refused.bytes, refused.free),
        (4 * 1024 * 1024, 1024 * 1024)
    );
    assert_eq!(census.snapshot().total(), 0);
    let made = census
        .create_texture(&device, "materials", ResourceClass::Texture, &texture(256))
        .unwrap();
    assert_eq!(census.snapshot().get(ResourceClass::Texture), 256 * 256 * 4);
    drop(made);
    assert_eq!(census.snapshot().total(), 0);
}

#[test]
fn a_resource_created_under_its_reservation_is_counted_once() {
    let device = device();
    let census = ledger(HEADROOM_BYTES + GIB);
    let reserved = census
        .reserve(
            ResourceClass::ShadowMap,
            "directional shadow depth",
            1024 * 1024,
        )
        .unwrap();
    let depth = reserved.create_texture(&device, &texture(256)).unwrap();
    assert_eq!(
        census.snapshot().get(ResourceClass::ShadowMap),
        256 * 256 * 4
    );
    // The rest of the reservation stays held for what the owner has yet to create.
    assert_eq!(reserved.bytes(), 1024 * 1024 - 256 * 256 * 4);
    assert_eq!(census.free(), Some(GIB - 1024 * 1024));
    drop(reserved);
    assert_eq!(census.free(), Some(GIB - 256 * 256 * 4));
    drop(depth);
    assert_eq!(census.free(), Some(GIB));
}

#[test]
fn a_buffer_is_admitted_before_it_is_created() {
    let device = device();
    let census = ledger(HEADROOM_BYTES + 4096);
    let descriptor = |size| wgpu::BufferDescriptor {
        label: Some("vertices"),
        size,
        usage: wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    };
    let refused = census
        .create_buffer(&device, "DL_Mesh", ResourceClass::Mesh, &descriptor(8192))
        .unwrap_err();
    assert_eq!(refused.owner, "DL_Mesh");
    let made = census
        .create_buffer(&device, "DL_Mesh", ResourceClass::Mesh, &descriptor(4096))
        .unwrap();
    assert_eq!(census.free(), Some(0));
    drop(made);
}

/// One owner may hold more than u64 bytes across classes; its report saturates and nothing
/// panics, also when the entries drop (gate d0f17204039c aborted in a destructor here).
#[test]
fn an_owner_total_past_u64_saturates_and_releases() {
    let census = MemoryCensus::new();
    let texture = census.track_owned(ResourceClass::Texture, "held", u64::MAX);
    let mesh = census.track_owned(ResourceClass::Mesh, "held", 1);
    assert_eq!(census.snapshot().total(), u128::from(u64::MAX) + 1);
    drop(mesh);
    drop(texture);
    assert_eq!(census.snapshot().total(), 0);
}

#[test]
fn same_class_unknown_capacity_counts_keep_wide_live_totals_and_release_on_last_clone() {
    let census = MemoryCensus::new();
    assert_eq!(census.capacity(), None);
    let largest = census
        .reserve(ResourceClass::Texture, "overflow", u64::MAX)
        .unwrap()
        .count(u64::MAX)
        .unwrap();
    let largest_clone = largest.clone();
    let extra = census
        .reserve(ResourceClass::Texture, "overflow", 1)
        .unwrap()
        .count(1)
        .unwrap();

    census.set_capacity(u64::MAX);
    assert_eq!(census.free(), Some(0));
    let refused = census
        .admits(ResourceClass::Texture, "overflow", 1)
        .unwrap_err();
    assert_eq!((refused.bytes, refused.free), (1, 0));
    let snapshot = census.snapshot();
    assert_eq!(snapshot.total(), u128::from(u64::MAX) + 1);
    assert_eq!(snapshot.get(ResourceClass::Texture), u64::MAX);

    drop(largest);
    assert_eq!(census.snapshot().total(), u128::from(u64::MAX) + 1);
    drop(largest_clone);
    assert_eq!(census.snapshot().total(), 1);
    drop(extra);
    assert_eq!(census.snapshot().total(), 0);
    assert_eq!(census.free(), Some(u64::MAX));
}

#[test]
fn owner_report_tracks_surviving_bytes_after_cross_class_total_overflow() {
    let census = MemoryCensus::new();
    let texture = census.track_owned(ResourceClass::Texture, "shared", u64::MAX);
    let mesh = census.track_owned(ResourceClass::Mesh, "shared", 1);
    assert_eq!(
        census.snapshot().owners(),
        &[("shared".to_owned(), u64::MAX)]
    );

    drop(texture);
    assert_eq!(census.snapshot().owners(), &[("shared".to_owned(), 1)]);
    drop(mesh);
    assert!(census.snapshot().owners().is_empty());
}

#[test]
fn a_refusal_passes_on_its_device_cause() {
    use crate::configuration::DriverAllocationError;
    let refusal = |cause| MemoryRefusal {
        owner: "pages".into(),
        class: ResourceClass::TerrainPage,
        bytes: 16,
        free: 8,
        cause,
    };
    let invalid = DriverAllocationError::Validation("bad usage".into());
    let rejected = refusal(Some(invalid.clone()));
    assert!(
        rejected
            .describe()
            .ends_with("GPU validation failed: bad usage")
    );
    assert_eq!(rejected.into_driver_error(), invalid);
    let full = refusal(None);
    assert_eq!(full.describe(), full.to_string());
    assert!(full.into_driver_error().is_out_of_memory());
}

#[test]
fn concurrent_reservations_do_not_overcommit_capacity() {
    let census = MemoryCensus::new();
    census.set_capacity(1024);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let mut handles = Vec::new();
    for index in 0..8 {
        let census = census.clone();
        let barrier = std::sync::Arc::clone(&barrier);
        handles.push((
            index,
            std::thread::spawn(move || {
                barrier.wait();
                census.reserve(ResourceClass::Mesh, &format!("worker-{index}"), 256)
            }),
        ));
    }
    let mut admitted = Vec::new();
    let mut refused = 0usize;
    for (index, handle) in handles {
        match handle.join().unwrap() {
            Ok(reservation) => admitted.push(reservation),
            Err(error) => {
                assert_eq!(error.class, ResourceClass::Mesh);
                assert_eq!(error.owner, format!("worker-{index}"));
                assert_eq!(error.bytes, 256);
                assert_eq!(error.free, 0);
                assert!(error.cause.is_none());
                refused += 1;
            }
        }
    }
    assert_eq!(admitted.len(), 4);
    assert_eq!(refused, 4);
    assert_eq!(census.free(), Some(0));
    drop(admitted);
    assert_eq!(census.free(), Some(1024));
}

#[test]
fn failed_device_creation_restores_the_reservation_and_releases_excess() {
    use crate::configuration::DriverAllocationError;
    let device = device();
    let census = MemoryCensus::new();
    census.set_capacity(64);
    let reserved = census.reserve(ResourceClass::Mesh, "draw", 16).unwrap();
    let mut descriptor = wgpu::BufferDescriptor {
        label: Some("reserved buffer"),
        size: 64,
        usage: wgpu::BufferUsages::empty(),
        mapped_at_creation: false,
    };
    let refusal = reserved.create_buffer(&device, &descriptor).unwrap_err();
    assert!(matches!(
        refusal.cause,
        Some(DriverAllocationError::Validation(_))
    ));
    assert_eq!(refusal.owner, "draw");
    assert_eq!((refusal.class, refusal.bytes), (ResourceClass::Mesh, 64));
    assert_eq!(reserved.bytes(), 16);
    assert_eq!(census.snapshot().total(), 0);
    assert_eq!(census.free(), Some(48));
    descriptor.usage = wgpu::BufferUsages::VERTEX;
    let buffer = reserved.create_buffer(&device, &descriptor).unwrap();
    assert_eq!(reserved.bytes(), 0);
    assert_eq!(census.free(), Some(0));
    assert_eq!(census.snapshot().get(ResourceClass::Mesh), 64);
    drop(buffer);
    assert_eq!(census.free(), Some(64));
}
