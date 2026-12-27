use std::cell::Cell;

use super::{buffers::BufferVersions, *};
use crate::StageId;

const MUTABLE: ResourceLifetime = ResourceLifetime::PersistentMutable;
const COMPUTE: wgpu::ShaderStages = wgpu::ShaderStages::COMPUTE;

thread_local! {
    static RANGE_GROWTH: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn version_range_growth() {
    RANGE_GROWTH.set(RANGE_GROWTH.get() + 1);
}

fn buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 512,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    })
}

pub(super) fn checked_group(
    device: &wgpu::Device,
    registry: &mut ResourceRegistry,
) -> CheckedBindings {
    let texture = super::registry_tests::texture(device);
    let key = registry
        .import(&texture, MUTABLE, Semantic::Unspecified, Some(1), &[])
        .unwrap();
    let textures = [TextureBinding {
        binding: 0,
        visibility: COMPUTE,
        view: registry
            .view(key, TextureRange::single(0, 0, wgpu::TextureAspect::All), 1)
            .unwrap(),
        samples: 1,
        semantic: Semantic::Unspecified,
        kind: TextureBindingKind::Sampled(wgpu::TextureSampleType::Float { filterable: false }),
    }];
    let key = registry
        .import_buffer(&buffer(device), MUTABLE, Some(1))
        .unwrap();
    let buffers = [BufferBinding {
        binding: 1,
        visibility: COMPUTE,
        view: registry.buffer_view(key, 0..16, 1).unwrap(),
        kind: BufferBindingKind::Uniform,
        dynamic_offset: Some(256),
    }];
    let samplers = [SamplerBinding {
        binding: 2,
        visibility: COMPUTE,
        sampler: CheckedSampler::new(device, &wgpu::SamplerDescriptor::default()),
    }];
    CheckedBindings::build_with_resources(device, registry, &textures, &buffers, &samplers).unwrap()
}

pub(super) fn operation_list(
    device: &wgpu::Device,
    group: &CheckedBindings,
) -> [TypedOperation; 2] {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl("@compute @workgroup_size(1) fn main() {}".into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    [7, 3].map(|index| {
        let mut operation = TypedOperation::new(
            RasterId::new(StageId::new("bindings", 1), index),
            TypedWork::Compute {
                pipeline: pipeline.clone(),
                bindings: vec![(0, group.clone())],
                workgroups: [1; 3],
            },
        );
        std::sync::Arc::make_mut(&mut operation.textures).push(ResourceUse::read(
            group.0.entries[0].view.clone(),
            UseKind::Sampled,
        ));
        std::sync::Arc::make_mut(&mut operation.buffers).push(group.0.buffers[0].clone());
        operation
    })
}

fn copied_slices(before: &CheckedBindings, after: &CheckedBindings) -> usize {
    // All five slices are nonempty and both owners are live, so a different address is a copy.
    [
        std::ptr::eq(before.0.entries.as_slice(), after.0.entries.as_slice()),
        std::ptr::eq(before.0.buffers.as_slice(), after.0.buffers.as_slice()),
        std::ptr::eq(before.dynamic_offsets(), after.dynamic_offsets()),
        std::ptr::eq(before.samplers(), after.samplers()),
        std::ptr::eq(before.layout_entries(), after.layout_entries()),
    ]
    .into_iter()
    .filter(|shared| !shared)
    .count()
}

#[test]
fn cost_compiled_operations_share_unchanged_binding_descriptors() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let group = checked_group(&device, &mut registry);
    let operations = operation_list(&device, &group);
    let mut copies = 0;
    for _ in 0..4 {
        let compiled = registry
            .compile_operations(&device, operations.to_vec())
            .unwrap();
        for (before, after) in operations.iter().zip(compiled.operations()) {
            assert_eq!(before.id, after.id);
            let before = before.bindings().next().unwrap();
            let after = after.bindings().next().unwrap();
            assert_eq!(before.group(), after.group());
            assert_eq!(before.layout(), after.layout());
            assert_eq!(after.dynamic_offsets(), [256]);
            copies += copied_slices(before, after);
        }
    }
    let key = group.0.buffers[0].view.allocation();
    registry.replace_buffer(key, &buffer(&device)).unwrap();
    assert!(
        matches!(registry.compile_operations(&device, operations.to_vec()), Err(ContractError::Pass { pass, source })
        if pass == operations[0].id && matches!(*source, ContractError::StaleAllocation(stale) if stale == key))
    );
    assert_eq!(copies, 0, "descriptor vectors were deep-copied");
}

#[test]
fn cost_buffer_version_validation_reuses_range_storage() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let key = registry
        .import_buffer(&buffer(&device), MUTABLE, Some(1))
        .unwrap();
    let view = |range, version| registry.buffer_view(key, range, version).unwrap();
    let mut versions = BufferVersions::default();
    for range in [0..16, 16..32, 32..48] {
        let write = BufferUse::write(view(range, 2), BufferUseKind::Storage);
        versions.validate(&registry, &write).unwrap();
    }
    let read = BufferUse::read(view(0..48, 2), BufferUseKind::Uniform);
    versions.validate(&registry, &read).unwrap();
    RANGE_GROWTH.set(0);
    for _ in 0..32 {
        versions.validate(&registry, &read).unwrap();
    }
    let allocations = RANGE_GROWTH.get();
    for (range, version) in [(0..48, 1), (0..64, 2)] {
        let read = BufferUse::read(view(range, version), BufferUseKind::Uniform);
        assert!(
            matches!(versions.validate(&registry, &read), Err(ContractError::Producer(rejected)) if rejected == key)
        );
    }
    assert_eq!(allocations, 0, "steady buffer version ranges allocated");
}
