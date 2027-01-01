use super::*;
use crate::operations_tests::buffer;

fn staged_upload_packet(
    device: &wgpu::Device,
) -> (
    ResourceRegistry,
    crate::contracts::CompiledOperations,
    wgpu::Texture,
) {
    let mut registry = ResourceRegistry::default();
    let destination = buffer(
        device,
        4 * 128,
        wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
    );
    let key = registry
        .import_buffer(&destination, ResourceLifetime::FrameLocal, None)
        .unwrap();
    let screen = texture(device);
    let mut operations = Vec::with_capacity(129);
    for index in 0..128_u32 {
        if index == 64 {
            operations.push(retained_texture_writer(device, &mut registry, &screen));
        }
        let start = u64::from(index) * 4;
        operations.push(TypedOperation::new(
            RasterId::new(StageId::new("staged upload", 0), index),
            TypedWork::Upload {
                destination: registry.buffer_view(key, start..start + 4, 1).unwrap(),
                bytes: vec![u8::try_from(index).expect("upload index fits u8"); 4],
            },
        ));
    }
    let packet = registry.compile_operations(device, operations).unwrap();
    (registry, packet, screen)
}

#[test]
fn program_then_features_stages_128_uploads_by_packet_position() {
    let (device, _) = crate::gpu_tests::gpu();
    let (registry, packet, screen) = staged_upload_packet(&device);
    let staging: Vec<Option<wgpu::Buffer>> = packet
        .upload_buffers()
        .unwrap()
        .iter()
        .map(|staged| staged.as_ref().map(|staged| staged.buffer.resource()))
        .collect();
    assert_eq!(staging.len(), packet.operations().len());
    assert_eq!(staging.iter().flatten().count(), 128);

    let pass = declaration(PassSlot::Opaque, DESTINATION);
    let entries = FrameEntries::ProgramThenFeatures {
        packet: &packet,
        registry: &registry,
        passes: std::slice::from_ref(&pass),
    };
    let views = [
        AttachmentView::new(SOURCE, &screen)
            .unwrap()
            .with_retained_contents(),
        AttachmentView::new(DESTINATION, &texture(&device)).unwrap(),
    ];
    let mut feature = FeaturePass::new(PassSlot::Opaque);
    feature.reads.push(SOURCE);
    let features = [FeatureDeclaration {
        effects: vec![],
        passes: vec![feature],
    }];
    let mut joined = registry.clone();
    crate::contracts::CompiledOperations::take_staged_pointer_entries();
    let raster = compile_entries(
        &device,
        Checks::Contract,
        &entries.project(),
        &views,
        &features,
        &mut joined,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    )
    .unwrap();
    assert_operation_staging(&raster, &staging);
    let generated_pointer_entries =
        crate::contracts::CompiledOperations::take_staged_pointer_entries();

    assert_mixed_upload_staging(&device, &registry, &packet, &views, &features, &pass);
    assert_eq!(
        generated_pointer_entries, 0,
        "ProgramThenFeatures should resolve packet staging by position"
    );
    let pointer_entries = crate::contracts::CompiledOperations::take_staged_pointer_entries();
    assert_eq!(
        pointer_entries, 128,
        "the Mixed path keeps pointer association for packet uploads"
    );
}
fn assert_operation_staging(raster: &StockRaster, expected: &[Option<wgpu::Buffer>]) {
    assert_eq!(raster.passes.len(), expected.len() + 1);
    for (pass, expected) in raster.passes.iter().zip(expected) {
        let StockPass::Program(program_index) = pass else {
            panic!("program operations must precede the feature pass");
        };
        let program = &raster.programs[*program_index];
        match (program.upload_staging(), expected) {
            (Some(actual), Some(expected)) => assert_eq!(
                actual, expected,
                "upload staging must stay associated with its packet position"
            ),
            (None, None) => {}
            _ => panic!("compiled operation staging did not match packet operation"),
        }
    }
}

fn mixed_entries<'a>(
    packet: &'a crate::contracts::CompiledOperations,
    pass: &'a PassDeclaration,
) -> Vec<AuthoredEntry<'a>> {
    let count = packet.operations().len();
    let mut entries = Vec::with_capacity(count + 1);
    for index in (0..count).rev() {
        entries.push(AuthoredEntry::Program {
            entry: PassEntry::nth(
                PassSlot::GameProgram,
                u32::try_from(count - index - 1).expect("test entry count fits u32"),
            ),
            operation: &packet.operations()[index],
        });
    }
    entries.push(AuthoredEntry::Feature(pass));
    entries
}
fn assert_mixed_upload_staging(
    device: &wgpu::Device,
    registry: &ResourceRegistry,
    packet: &crate::contracts::CompiledOperations,
    views: &[AttachmentView],
    features: &[FeatureDeclaration],
    pass: &PassDeclaration,
) {
    let explicit = mixed_entries(packet, pass);
    let mixed = FrameEntries::Mixed {
        entries: &explicit,
        imports: ProgramImports::from_packet(registry, packet),
    };
    let mut joined = registry.clone();
    crate::contracts::CompiledOperations::take_staged_pointer_entries();
    let raster = compile_entries(
        device,
        Checks::Contract,
        &mixed.project(),
        views,
        features,
        &mut joined,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    )
    .unwrap();
    let expected: Vec<Option<wgpu::Buffer>> = packet
        .upload_buffers()
        .unwrap()
        .iter()
        .rev()
        .map(|staged| staged.as_ref().map(|staged| staged.buffer.resource()))
        .collect();
    assert_operation_staging(&raster, &expected);
}

#[test]
fn admitted_uploads_share_access_storage_across_the_frame() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let dest = buffer(&device, 16, wgpu::BufferUsages::COPY_DST);
    let key = registry
        .import_buffer(&dest, ResourceLifetime::FrameLocal, None)
        .unwrap();
    let allocations = |count| {
        let operations = (0..count)
            .map(|i| {
                TypedOperation::new(
                    RasterId::new(StageId::new("constants", 0), i),
                    TypedWork::Upload {
                        destination: registry.buffer_view(key, 0..16, i + 1).unwrap(),
                        bytes: vec![0; 16],
                    },
                )
            })
            .collect();
        let packet = registry.compile_operations(&device, operations).unwrap();
        let _staging = packet.upload_buffers().unwrap();
        let entries = FrameEntries::ProgramThenFeatures {
            packet: &packet,
            registry: &registry,
            passes: &[],
        };
        let compile = || {
            compile_entries(
                &device,
                Checks::Contract,
                &entries.project(),
                &[],
                &[],
                &mut registry.clone(),
                &worldrunner_render_gpu::census::MemoryCensus::new(),
            )
            .unwrap()
        };
        drop(compile());
        allocation_counter::measure(|| drop(compile())).count_total
    };
    let [small, large] = [4, 128].map(allocations);
    assert!(
        large <= small,
        "stock upload allocations grew from {small} to {large}"
    );
}

#[test]
fn admitted_copies_recheck_the_first_conflicting_prepared_write() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let targets = [texture(&device), texture(&device)];
    let mut operations = Vec::new();
    for (ordinal, target) in targets.iter().enumerate() {
        let mut copy = retained_texture_writer(&device, &mut registry, target);
        copy.id.occurrence = u32::try_from(ordinal).unwrap();
        operations.push(copy);
    }
    let packet = registry.compile_operations(&device, operations).unwrap();
    let entries = FrameEntries::ProgramThenFeatures {
        packet: &packet,
        registry: &registry,
        passes: &[],
    };
    let compile = |views: &[AttachmentView]| {
        compile_entries(
            &device,
            Checks::Contract,
            &entries.project(),
            views,
            &[],
            &mut registry.clone(),
            &worldrunner_render_gpu::census::MemoryCensus::new(),
        )
    };
    compile(&[]).unwrap();
    let prepared = [
        AttachmentView::new(DESTINATION, &targets[1])
            .unwrap()
            .with_prepared_contents(),
        AttachmentView::new(SOURCE, &targets[0])
            .unwrap()
            .with_prepared_contents(),
    ];
    for (index, views) in [(0, &prepared[..]), (1, &prepared[..1])] {
        let operation = &packet.operations()[index];
        let TypedWork::CopyTexture { destination, .. } = &operation.work else {
            unreachable!()
        };
        let Err(error) = compile(views) else {
            panic!("stale write accepted")
        };
        assert!(
            matches!(&error, FrameError::ResourceContract(ContractError::Pass { pass, source })
            if *pass == operation.id && matches!(**source, ContractError::Producer(key) if key == destination.view.allocation())),
            "{error:?}"
        );
    }
    compile(&[]).unwrap();
}

#[test]
fn packet_without_uploads_keeps_staging_empty_and_encodes() {
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let registry = ResourceRegistry::default();
    let compute = compute_operation(&device, 0, [1, 1, 1]);
    let operations = (0..128)
        .map(|index| {
            let mut op = compute.clone();
            op.id.occurrence = index;
            op
        })
        .collect();
    let packet = registry.compile_operations(&device, operations).unwrap();
    for _ in 0..2 {
        let measured = allocation_counter::measure(|| {
            assert!(packet.upload_buffers().unwrap().is_empty());
        });
        assert_eq!(measured.count_total, 0, "staging lookup must not allocate");
    }
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    packet
        .encode_checked(&registry, &mut encoder, None)
        .unwrap();
    encoder.finish();
}

#[cfg(feature = "test-support")]
#[test]
fn sparse_staging_preserves_ordinals_and_trace_without_uploads() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = crate::test_authority(&queue);
    let mut registry = ResourceRegistry::default();
    let target = buffer(&device, 4, wgpu::BufferUsages::COPY_DST);
    let key = registry
        .import_buffer(&target, ResourceLifetime::FrameLocal, None)
        .unwrap();
    for has_upload in [false, true] {
        let mut operations = vec![compute_operation(&device, 0, [1; 3])];
        if has_upload {
            operations.push(crate::operations_tests::upload(
                registry.buffer_view(key, 0..4, 1).unwrap(),
                &[1, 2, 3, 4],
            ));
        }
        operations.push(compute_operation(&device, 1, [1; 3]));
        let packet = registry.compile_operations(&device, operations).unwrap();
        let entries = FrameEntries::ProgramThenFeatures {
            packet: &packet,
            registry: &registry,
            passes: &[],
        };
        let raster = compile_entries(
            &device,
            Checks::Contract,
            &entries.project(),
            &[],
            &[],
            &mut registry.clone(),
            &worldrunner_render_gpu::census::MemoryCensus::new(),
        )
        .unwrap();
        let mut encoder = authority.begin(&device).unwrap();
        let trace = packet
            .encode_checked_with_trace(&registry, &mut encoder, &authority, None)
            .unwrap();
        assert!(trace.complete);
        assert_eq!(trace.rows.len(), packet.operations().len());
        for (index, row) in trace.rows.iter().enumerate() {
            assert_eq!(row.ordinal, index);
            assert!(std::ptr::eq(
                row.operation(&packet).unwrap(),
                &raw const packet.operations()[index]
            ));
            assert_eq!(row.staging.is_some(), has_upload && index == 1);
            assert_eq!(
                row.staging.as_ref(),
                raster.programs[index].upload_staging()
            );
        }
    }
}

#[test]
fn census_ordered_upload_staging_counts_once_and_releases_on_packet_drop() {
    use worldrunner_render_gpu::census::ResourceClass;
    let (device, queue) = crate::gpu_tests::gpu();
    let authority = crate::test_authority(&queue);
    let census = authority.census().clone();
    let baseline = census.snapshot().get(ResourceClass::Staging);
    let mut registry = ResourceRegistry::default();
    let destination = buffer(
        &device,
        8,
        wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
    );
    let key = registry
        .import_buffer(&destination, ResourceLifetime::FrameLocal, None)
        .unwrap();
    let mut second =
        crate::operations_tests::upload(registry.buffer_view(key, 4..8, 2).unwrap(), &[5, 6, 7, 8]);
    second.id.occurrence = 1;
    let operations = vec![
        crate::operations_tests::upload(registry.buffer_view(key, 0..4, 1).unwrap(), &[1, 2, 3, 4]),
        second,
    ];
    let prepared = authority
        .prepare(&device, |_, publications| {
            let packet = registry
                .compile_operations_with_census(
                    &device,
                    publications.authority().census(),
                    operations.clone(),
                )
                .unwrap();
            assert_eq!(packet.upload_buffers().unwrap().len(), 2);
            assert_eq!(census.snapshot().get(ResourceClass::Staging), baseline + 8);
            assert_eq!(
                census
                    .snapshot()
                    .owners()
                    .iter()
                    .filter(|(owner, _)| owner == "ordered upload staging")
                    .map(|(_, bytes)| *bytes)
                    .sum::<u64>(),
                8
            );
            drop(packet);
            assert_eq!(census.snapshot().get(ResourceClass::Staging), baseline);
            Ok::<_, ()>(())
        })
        .unwrap();
    prepared.cancel();
    assert_eq!(census.snapshot().get(ResourceClass::Staging), baseline);
}

#[test]
fn ordered_upload_staging_counts_while_the_packet_lives() {
    use worldrunner_render_gpu::census::ResourceClass;
    let (device, queue) = crate::gpu_tests::gpu();
    let authority = crate::test_authority(&queue);
    let census = authority.census().clone();
    assert_eq!(census.snapshot().get(ResourceClass::Staging), 0);
    let mut registry = ResourceRegistry::default();
    let destination = buffer(
        &device,
        4,
        wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
    );
    let key = registry
        .import_buffer(&destination, ResourceLifetime::FrameLocal, None)
        .unwrap();
    let operations = vec![crate::operations_tests::upload(
        registry.buffer_view(key, 0..4, 1).unwrap(),
        &[1, 2, 3, 4],
    )];
    let prepared = authority
        .prepare(&device, |_, publications| {
            let packet = registry
                .compile_operations_with_census(
                    &device,
                    publications.authority().census(),
                    operations,
                )
                .unwrap();
            let staging = packet.upload_buffers().unwrap();
            assert_eq!(staging.len(), 1);
            assert!(staging[0].is_some());
            assert_eq!(
                census.snapshot().get(ResourceClass::Staging),
                4,
                "staged upload bytes count while the packet holds them"
            );
            assert_eq!(
                census.snapshot().owners(),
                &[("ordered upload staging".to_owned(), 4)]
            );
            Ok::<_, ()>(())
        })
        .unwrap();
    prepared.cancel();
    assert_eq!(
        census.snapshot().get(ResourceClass::Staging),
        0,
        "dropping the packet releases the staging count"
    );
}

#[test]
fn upload_staging_refused_for_memory_succeeds_on_the_same_packet_once_memory_is_free() {
    use worldrunner_render_gpu::census::ResourceClass;
    let (device, queue) = crate::gpu_tests::gpu();
    let authority = crate::test_authority(&queue);
    let census = authority.census().clone();
    let mut registry = ResourceRegistry::default();
    let destination = buffer(&device, 8, wgpu::BufferUsages::COPY_DST);
    let key = registry
        .import_buffer(&destination, ResourceLifetime::FrameLocal, None)
        .unwrap();
    let mut second =
        crate::operations_tests::upload(registry.buffer_view(key, 4..8, 2).unwrap(), &[5, 6, 7, 8]);
    second.id.occurrence = 1;
    let operations = vec![
        crate::operations_tests::upload(registry.buffer_view(key, 0..4, 1).unwrap(), &[1, 2, 3, 4]),
        second,
    ];
    let packet = registry
        .compile_operations_with_census(&device, &census, operations)
        .unwrap();
    let before = census.snapshot();
    // The first upload fits and the second does not.
    census.set_capacity(u64::try_from(before.total()).unwrap() + 4);

    assert!(matches!(
        packet.upload_buffers(),
        Err(crate::contracts::ContractError::Memory(_))
    ));
    assert_eq!(census.snapshot(), before);

    census.set_capacity(u64::MAX);
    assert_eq!(packet.upload_buffers().unwrap().iter().flatten().count(), 2);
    assert_eq!(
        census.snapshot().get(ResourceClass::Staging),
        before.get(ResourceClass::Staging) + 8
    );
}

/// Records one four byte upload with `record`, which drops the packet, and returns the staging
/// bytes counted before the frame ends and after it is cancelled.
fn staging_after_packet_drop(
    record: impl FnOnce(
        &wgpu::Device,
        &ResourceRegistry,
        crate::contracts::CompiledOperations,
        &mut wgpu::CommandEncoder,
    ),
) -> [u64; 2] {
    use worldrunner_render_gpu::census::ResourceClass;
    let (device, queue) = crate::gpu_tests::gpu();
    let authority = crate::test_authority(&queue);
    let census = authority.census().clone();
    let mut registry = ResourceRegistry::default();
    let destination = buffer(&device, 4, wgpu::BufferUsages::COPY_DST);
    let key = registry
        .import_buffer(&destination, ResourceLifetime::FrameLocal, None)
        .unwrap();
    let upload =
        crate::operations_tests::upload(registry.buffer_view(key, 0..4, 1).unwrap(), &[1, 2, 3, 4]);
    let packet = registry
        .compile_operations_with_census(&device, &census, vec![upload])
        .unwrap();
    let mut frame = authority.begin(&device).unwrap();
    record(&device, &registry, packet, &mut frame);
    let recorded = census.snapshot().get(ResourceClass::Staging);
    frame.finish().cancel();
    [recorded, census.snapshot().get(ResourceClass::Staging)]
}

#[test]
fn encoded_upload_staging_counts_until_its_frame_ends() {
    let counted = staging_after_packet_drop(|_, registry, packet, encoder| {
        packet.encode(registry, encoder, None, |_, _| {}).unwrap();
    });
    assert_eq!(counted, [4, 0], "recorded, cancelled");
}

#[test]
fn scheduled_upload_staging_counts_until_its_frame_ends() {
    let counted = staging_after_packet_drop(|device, registry, packet, encoder| {
        let entries = FrameEntries::ProgramThenFeatures {
            packet: &packet,
            registry,
            passes: &[],
        };
        let raster = compile_entries(
            device,
            Checks::Contract,
            &entries.project(),
            &[],
            &[],
            &mut registry.clone(),
            &worldrunner_render_gpu::census::MemoryCensus::new(),
        )
        .unwrap();
        raster.preflight_programs(entries, encoder).unwrap();
    });
    assert_eq!(counted, [4, 0], "recorded, cancelled");
}
