use super::{
    BufferUse, BufferUseKind, BufferVersions, ContractError, ResourceLifetime, ResourceRegistry,
};
use crate::operations_tests::buffer;
use wgpu::BufferUsages;

fn uniform_reads(
    registry: &ResourceRegistry,
    key: super::AllocationKey,
    draws: u64,
    stride: u64,
    bytes: u64,
) -> Vec<BufferUse> {
    (0..draws)
        .map(|draw| {
            let offset = draw * stride;
            let view = registry
                .buffer_view(key, offset..offset + bytes, 1)
                .unwrap();
            BufferUse::read(view, BufferUseKind::Uniform)
        })
        .collect()
}

#[test]
fn packed_uniform_reads_do_not_allocate_buffer_version_ranges() {
    const DRAWS: u64 = 64;
    const STRIDE: u64 = 256;
    const UNIFORM_BYTES: u64 = 64;

    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let constants = buffer(
        &device,
        DRAWS * STRIDE,
        BufferUsages::COPY_DST | BufferUsages::UNIFORM,
    );
    let key = registry
        .import_buffer(&constants, ResourceLifetime::FrameLocal, None)
        .unwrap();
    let upload = BufferUse::write(
        registry.buffer_view(key, 0..constants.size(), 1).unwrap(),
        BufferUseKind::Copy,
    );
    let uniforms = uniform_reads(&registry, key, DRAWS, STRIDE, UNIFORM_BYTES);
    let geometry = [
        (BufferUsages::VERTEX, BufferUseKind::Vertex, 96),
        (BufferUsages::INDEX, BufferUseKind::Index, 12),
    ]
    .map(|(usage, kind, size)| {
        let backing = buffer(&device, size, usage);
        let key = registry
            .import_buffer(&backing, ResourceLifetime::ImportedReadOnly, Some(0))
            .unwrap();
        BufferUse::read(registry.buffer_view(key, 0..size, 0).unwrap(), kind)
    });

    let mut versions = BufferVersions::default();
    versions.validate(&registry, &upload).unwrap();
    // Start with a binding whose endpoints are both inside the uploaded range.
    let first = allocation_counter::measure(|| {
        versions.validate(&registry, &uniforms[1]).unwrap();
    });
    let repeated = allocation_counter::measure(|| {
        for _ in 0..4 {
            for uniform in &uniforms {
                for usage in std::iter::once(uniform).chain(&geometry) {
                    versions.validate(&registry, usage).unwrap();
                }
            }
        }
    });
    assert_eq!(
        repeated.count_total, 0,
        "repeated uniform and geometry reads allocated ({} bytes)",
        repeated.bytes_total
    );
    assert_eq!(
        first.count_total, 0,
        "the first uniform subrange read allocated boundary storage ({} bytes)",
        first.bytes_total
    );
}

#[test]
fn partial_buffer_overwrite_preserves_edges_and_rejects_stale_spans() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let key = registry
        .import_buffer(
            &range_buffer(&device),
            ResourceLifetime::PersistentMutable,
            None,
        )
        .unwrap();
    let view = |range, version| registry.buffer_view(key, range, version).unwrap();
    let mut versions = BufferVersions::default();
    for (range, version) in [(0..64, 1), (16..48, 2)] {
        let write = BufferUse::write(view(range, version), BufferUseKind::Storage);
        versions.validate(&registry, &write).unwrap();
    }
    for (range, version) in [(0..64, 1), (0..32, 2), (32..64, 2)] {
        let read = BufferUse::read(view(range, version), BufferUseKind::Uniform);
        assert_eq!(
            versions.validate(&registry, &read),
            Err(ContractError::Producer(key)),
            "mixed span {read:?}"
        );
    }
    for (range, version) in [(0..16, 1), (16..48, 2), (48..64, 1)] {
        let read = BufferUse::read(view(range, version), BufferUseKind::Uniform);
        versions.validate(&registry, &read).unwrap();
    }

    let wrong_before = BufferUse::read_write(view(16..48, 3), 1, BufferUseKind::Storage);
    assert_eq!(
        versions.validate(&registry, &wrong_before),
        Err(ContractError::Producer(key))
    );
    let read_write = BufferUse::read_write(view(16..48, 3), 2, BufferUseKind::Storage);
    versions.validate(&registry, &read_write).unwrap();
    let updated = BufferUse::read(view(16..48, 3), BufferUseKind::Uniform);
    versions.validate(&registry, &updated).unwrap();
}

#[test]
fn buffer_gaps_use_only_the_imported_initial_version() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    for initial in [None, Some(0)] {
        let mut registry = ResourceRegistry::default();
        let key = registry
            .import_buffer(
                &range_buffer(&device),
                ResourceLifetime::PersistentMutable,
                initial,
            )
            .unwrap();
        let view = |range, version| registry.buffer_view(key, range, version).unwrap();
        let mut versions = BufferVersions::default();
        for range in [0..16, 32..48] {
            let write = BufferUse::write(view(range.clone(), 1), BufferUseKind::Storage);
            versions.validate(&registry, &write).unwrap();
            let read = BufferUse::read(view(range, 1), BufferUseKind::Uniform);
            versions.validate(&registry, &read).unwrap();
        }

        for (range, version) in [(0..48, 1), (16..32, 1), (0..32, 0)] {
            let read = BufferUse::read(view(range, version), BufferUseKind::Uniform);
            assert_eq!(
                versions.validate(&registry, &read),
                Err(ContractError::Producer(key)),
                "mixed or unwritten range {read:?}, initial {initial:?}"
            );
        }
        for range in [16..32, 48..64] {
            let read = BufferUse::read(view(range, 0), BufferUseKind::Uniform);
            let expected = initial.ok_or(ContractError::Producer(key)).map(|_| ());
            assert_eq!(
                versions.validate(&registry, &read),
                expected,
                "gap {read:?}, initial {initial:?}"
            );
        }
    }
}

#[test]
fn replacement_buffer_generation_starts_without_old_versions() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let key = registry
        .import_buffer(
            &range_buffer(&device),
            ResourceLifetime::PersistentMutable,
            Some(1),
        )
        .unwrap();
    let old = registry.buffer_view(key, 0..32, 5).unwrap();
    let mut versions = BufferVersions::default();
    versions
        .validate(
            &registry,
            &BufferUse::write(old.clone(), BufferUseKind::Storage),
        )
        .unwrap();

    let replacement = registry
        .replace_buffer(key, &range_buffer(&device))
        .unwrap();
    assert_eq!(replacement.id(), key.id());
    assert_eq!(replacement.generation(), key.generation() + 1);
    let stale = BufferUse::read(old, BufferUseKind::Uniform);
    assert_eq!(
        versions.validate(&registry, &stale),
        Err(ContractError::StaleAllocation(key))
    );
    let view = |range, version| registry.buffer_view(replacement, range, version).unwrap();
    for (range, version) in [(0..32, 5), (32..64, 1)] {
        let read = BufferUse::read(view(range, version), BufferUseKind::Uniform);
        assert_eq!(
            versions.validate(&registry, &read),
            Err(ContractError::Producer(replacement))
        );
    }

    let first = view(0..32, 0);
    versions
        .validate(
            &registry,
            &BufferUse::write(first.clone(), BufferUseKind::Storage),
        )
        .unwrap();
    versions
        .validate(&registry, &BufferUse::read(first, BufferUseKind::Uniform))
        .unwrap();
}

fn range_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    buffer(device, 64, BufferUsages::STORAGE | BufferUsages::UNIFORM)
}

#[test]
fn every_subrange_matches_a_byte_oracle_after_split_join_and_overwrite() {
    let indices = |range: std::ops::Range<u64>| {
        usize::try_from(range.start).unwrap()..usize::try_from(range.end).unwrap()
    };
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    for initial in [None, Some(0)] {
        let mut registry = ResourceRegistry::default();
        let gpu_buffer = crate::operations_tests::buffer(&device, 16, wgpu::BufferUsages::STORAGE);
        let key = registry
            .import_buffer(&gpu_buffer, ResourceLifetime::PersistentMutable, initial)
            .unwrap();
        let mut versions = BufferVersions::default();
        let mut bytes = [initial; 16];
        let writes = [
            (1..6, 1),
            (8..14, 1),
            (6..8, 1),
            (4..10, 2),
            (2..5, 3),
            (13..16, 3),
            (0..2, 3),
            (5..13, 3),
            (3..7, 4),
            (8..10, 5),
            (1..15, 6),
            (0..16, 7),
            (0..16, 8),
        ];
        for (written, version) in writes {
            let write = BufferUse::write(
                registry.buffer_view(key, written.clone(), version).unwrap(),
                BufferUseKind::Storage,
            );
            versions.validate(&registry, &write).unwrap();
            bytes[indices(written.clone())].fill(Some(version));
            for start in 0..16 {
                for end in start + 1..=16 {
                    for candidate in 0..=version + 1 {
                        let range = start..end;
                        let expected = bytes[indices(range.clone())]
                            .iter()
                            .all(|&byte| byte == Some(candidate));
                        let read = BufferUse::read(
                            registry.buffer_view(key, range.clone(), candidate).unwrap(),
                            BufferUseKind::Storage,
                        );
                        let result = versions.validate(&registry, &read);
                        assert_eq!(
                            result,
                            if expected {
                                Ok(())
                            } else {
                                Err(ContractError::Producer(key))
                            },
                            "{initial:?} after {written:?} v{version}: {range:?} v{candidate}"
                        );
                    }
                }
            }
        }
    }
}
