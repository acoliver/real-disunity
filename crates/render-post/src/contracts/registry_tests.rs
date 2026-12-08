use std::cell::Cell;

use super::{
    AllocationKey, ContractError, ResourceLifetime, ResourceRegistry, Semantic, TextureRange,
};

thread_local! {
    static PROBES: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn probe() {
    PROBES.set(PROBES.get() + 1);
}

const MUTABLE: ResourceLifetime = ResourceLifetime::PersistentMutable;
const READ_ONLY: ResourceLifetime = ResourceLifetime::ImportedReadOnly;

pub(super) fn texture(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: false,
    })
}

fn import(
    registry: &mut ResourceRegistry,
    texture: &wgpu::Texture,
    lifetime: ResourceLifetime,
) -> AllocationKey {
    registry
        .import(texture, lifetime, Semantic::Unspecified, Some(1), &[])
        .unwrap()
}

fn assert_lookups(registry: &ResourceRegistry) {
    registry.assert_allocation_indices();
    for entry in &registry.allocations {
        let linear = registry
            .allocations
            .iter()
            .find(|candidate| candidate.key == entry.key)
            .unwrap();
        assert!(std::ptr::eq(
            registry.allocation(entry.key).unwrap(),
            linear
        ));
    }
    for entry in &registry.buffers {
        let linear = registry
            .buffers
            .iter()
            .find(|candidate| candidate.key == entry.key)
            .unwrap();
        assert!(std::ptr::eq(
            registry.buffer_allocation(entry.key).unwrap(),
            linear
        ));
    }
}

#[test]
fn allocation_lookup_work_does_not_grow_with_registry_size() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let last = (0..128)
        .map(|_| {
            (
                import(&mut registry, &texture(&device), MUTABLE),
                registry
                    .import_buffer(&buffer(&device), MUTABLE, None)
                    .unwrap(),
            )
        })
        .last()
        .unwrap();
    PROBES.set(0);
    assert_eq!(registry.allocation(last.0).unwrap().key, last.0);
    assert_eq!(registry.buffer_allocation(last.1).unwrap().key, last.1);
    let probes = PROBES.get();
    assert_eq!(probes, 2, "one indexed probe per key lookup");
}

#[test]
fn allocation_lookups_track_import_replacement_retirement_and_join() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let (original_texture, original_buffer) = (texture(&device), buffer(&device));
    let mut native = ResourceRegistry::default();
    let tex = import(&mut native, &original_texture, MUTABLE);
    let buf = native
        .import_buffer(&original_buffer, READ_ONLY, Some(1))
        .unwrap();
    assert_eq!(import(&mut native, &original_texture, MUTABLE), tex);
    assert_eq!(
        native
            .import_buffer(&original_buffer, READ_ONLY, Some(1))
            .unwrap(),
        buf
    );
    assert_lookups(&native);

    native.upgrade_buffer_lifetime(buf, MUTABLE).unwrap();
    assert_lookups(&native);
    let new_texture = texture(&device);
    let new_buffer = buffer(&device);
    let new_tex = native.replace(tex, &new_texture).unwrap();
    let new_buf = native.replace_buffer(buf, &new_buffer).unwrap();
    assert_eq!(
        (new_tex.id(), new_tex.generation()),
        (tex.id(), tex.generation() + 1)
    );
    assert_eq!(
        (new_buf.id(), new_buf.generation()),
        (buf.id(), buf.generation() + 1)
    );
    assert_lookups(&native);

    let mut joined = ResourceRegistry::default();
    import(&mut joined, &texture(&device), MUTABLE);
    joined
        .import_buffer(&buffer(&device), MUTABLE, None)
        .unwrap();
    joined.join(&native).unwrap();
    joined.join(&native).unwrap();
    assert_lookups(&joined);
    assert_lookups(&joined.clone());
    assert_eq!(
        joined
            .import_stock(&new_texture, None, Some(&native))
            .unwrap(),
        new_tex
    );
    assert_eq!(joined.allocation(new_tex).unwrap().texture, new_texture);
    assert_eq!(
        joined.buffer_allocation(new_buf).unwrap().buffer,
        new_buffer
    );
    assert!(
        matches!(joined.allocation(tex), Err(ContractError::StaleAllocation(key)) if key == tex)
    );
    assert!(
        matches!(joined.buffer_allocation(buf), Err(ContractError::StaleAllocation(key)) if key == buf)
    );
    assert!(
        matches!(joined.import(&original_texture, MUTABLE, Semantic::Unspecified, None, &[]), Err(ContractError::StaleAllocation(key)) if key == tex)
    );
    assert!(
        matches!(joined.import_buffer(&original_buffer, MUTABLE, None), Err(ContractError::StaleAllocation(key)) if key == buf)
    );
}

#[test]
fn allocation_validation_preserves_range_identity_and_read_only_errors() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let tex = import(&mut registry, &texture(&device), READ_ONLY);
    let buf = registry
        .import_buffer(&buffer(&device), READ_ONLY, None)
        .unwrap();
    assert!(
        matches!(registry.replace(tex, &texture(&device)), Err(ContractError::ReadOnlyReplacement(key)) if key == tex)
    );
    assert!(
        matches!(registry.replace_buffer(buf, &buffer(&device)), Err(ContractError::ReadOnlyReplacement(key)) if key == buf)
    );
    assert!(
        matches!(registry.view(tex, TextureRange::single(1, 0, wgpu::TextureAspect::All), 1), Err(ContractError::Range(key)) if key == tex)
    );
    assert!(
        matches!(registry.buffer_view(buf, 0..17, 1), Err(ContractError::Range(key)) if key == buf)
    );

    let mut view = registry
        .view(tex, TextureRange::single(0, 0, wgpu::TextureAspect::All), 1)
        .unwrap();
    view.view = texture(&device).create_view(&wgpu::TextureViewDescriptor::default());
    assert!(matches!(registry.check_view(&view), Err(ContractError::Identity(key)) if key == tex));
    let mut view = registry.buffer_view(buf, 0..16, 1).unwrap();
    view.buffer = buffer(&device);
    assert!(
        matches!(registry.check_buffer(&view), Err(ContractError::Identity(key)) if key == buf)
    );
    assert_lookups(&registry);
}

#[test]
fn allocation_lookup_survives_a_partially_rejected_join() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut native = ResourceRegistry::default();
    let tex = import(&mut native, &texture(&device), MUTABLE);
    let buf = native
        .import_buffer(&buffer(&device), MUTABLE, None)
        .unwrap();
    let conflict = buffer(&device);
    let rejected = native.import_buffer(&conflict, MUTABLE, None).unwrap();
    let mut joined = ResourceRegistry::default();
    joined.import_buffer(&conflict, MUTABLE, None).unwrap();
    assert!(matches!(joined.join(&native), Err(ContractError::Identity(key)) if key == rejected));
    assert_lookups(&joined);
    assert_eq!(joined.allocation(tex).unwrap().key, tex);
    assert_eq!(joined.buffer_allocation(buf).unwrap().key, buf);
    assert!(
        matches!(joined.buffer_allocation(rejected), Err(ContractError::StaleAllocation(key)) if key == rejected)
    );
}

#[test]
fn allocation_lookups_preserve_stock_imports_and_leased_identity() {
    use worldrunner_render_gpu::submission::{FrameOwner, LeaseError, SubmissionAuthority};

    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    let mut owner = FrameOwner::new((), &authority);
    let foreign = FrameOwner::new((), &authority);
    let mut registry = ResourceRegistry::default();
    let stock = registry
        .import_stock(&texture(&device), None, None)
        .unwrap();
    assert_eq!(registry.allocation(stock).unwrap().key, stock);
    let leased = texture(&device);
    let lease = owner.lease();
    let key = registry
        .import_leased(&leased, &lease, Semantic::Unspecified, None)
        .unwrap();
    assert_eq!(
        registry
            .import_leased(&leased, &lease, Semantic::Unspecified, None)
            .unwrap(),
        key
    );
    assert_lookups(&registry);
    assert!(
        matches!(registry.import_leased(&leased, &foreign.lease(), Semantic::Unspecified, None), Err(ContractError::Identity(rejected)) if rejected == key)
    );
    assert!(
        matches!(registry.replace(key, &texture(&device)), Err(ContractError::Identity(rejected)) if rejected == key)
    );
    owner.retire().unwrap();
    assert!(matches!(
        registry.allocation(key),
        Err(ContractError::Lease(LeaseError::Expired))
    ));
}

#[test]
fn join_lookup_work_does_not_grow_with_registry_size() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut joined = ResourceRegistry::default();
    for _ in 0..127 {
        import(&mut joined, &texture(&device), MUTABLE);
        joined
            .import_buffer(&buffer(&device), MUTABLE, None)
            .unwrap();
    }
    let mut native = ResourceRegistry::default();
    import(&mut native, &texture(&device), MUTABLE);
    native
        .import_buffer(&buffer(&device), MUTABLE, None)
        .unwrap();
    joined.join(&native).unwrap();
    PROBES.set(0);
    joined.join(&native).unwrap();
    assert_eq!(PROBES.get(), 2, "one indexed probe per shared entry");
}

#[test]
fn join_rejects_divergent_replacements_with_the_same_key() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut native = ResourceRegistry::default();
    let key = import(&mut native, &texture(&device), MUTABLE);
    let mut joined = native.clone();
    let new = native.replace(key, &texture(&device)).unwrap();
    assert_eq!(joined.replace(key, &texture(&device)).unwrap(), new);
    assert!(matches!(joined.join(&native), Err(ContractError::Identity(key)) if key == new));

    let mut native = ResourceRegistry::default();
    let key = native
        .import_buffer(&buffer(&device), MUTABLE, None)
        .unwrap();
    let mut joined = native.clone();
    let new = native.replace_buffer(key, &buffer(&device)).unwrap();
    assert_eq!(joined.replace_buffer(key, &buffer(&device)).unwrap(), new);
    assert!(matches!(joined.join(&native), Err(ContractError::Identity(key)) if key == new));
}

#[test]
fn executor_cost_sampled_validation_probes_once_and_rechecks_versions_and_identity() {
    use super::{ResourceUse, UseKind, validation::Versions};

    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let key = import(&mut registry, &texture(&device), MUTABLE);
    let read = |registry: &ResourceRegistry, key, version| {
        ResourceUse::read(
            registry
                .view(
                    key,
                    TextureRange::single(0, 0, wgpu::TextureAspect::All),
                    version,
                )
                .unwrap(),
            UseKind::Sampled,
        )
    };
    let validate = |registry: &ResourceRegistry, usage| {
        registry.validate_accesses(&device, &[usage], &mut Versions::default())
    };
    let old = read(&registry, key, 1);
    PROBES.set(0);
    validate(&registry, old.clone()).unwrap();
    let probes = PROBES.get();
    let wrong = read(&registry, key, 2);
    assert!(
        matches!(validate(&registry, wrong), Err(ContractError::Producer(rejected)) if rejected == key)
    );
    registry.replace(key, &texture(&device)).unwrap();
    assert!(
        matches!(validate(&registry, old), Err(ContractError::StaleAllocation(stale)) if stale == key)
    );
    assert_eq!(probes, 1, "allocation-key probes for one sampled read");
}
