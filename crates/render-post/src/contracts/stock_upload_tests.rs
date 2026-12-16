use super::*;
use crate::operations_tests::buffer;

#[test]
fn program_then_features_stages_128_uploads_by_packet_position() {
    let (device, _) = crate::gpu_tests::gpu();
    let mut registry = ResourceRegistry::default();
    let destination = buffer(
        &device,
        4 * 128,
        wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
    );
    let key = registry
        .import_buffer(&destination, ResourceLifetime::FrameLocal, None)
        .unwrap();
    let screen = texture(&device);
    let mut operations = Vec::with_capacity(129);
    for index in 0..128_u32 {
        if index == 64 {
            operations.push(retained_texture_writer(&device, &mut registry, &screen));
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
    let packet = registry.compile_operations(&device, operations).unwrap();
    let staging = packet.upload_buffers();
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
    )
    .unwrap();
    assert_operation_staging(&raster, staging);
    let generated_pointer_entries =
        crate::contracts::CompiledOperations::take_staged_pointer_entries();

    let count = packet.operations().len();
    let mut explicit = Vec::with_capacity(count + 1);
    for index in (0..count).rev() {
        explicit.push(AuthoredEntry::Program {
            entry: PassEntry::nth(
                PassSlot::GameProgram,
                u32::try_from(count - index - 1).expect("test entry count fits u32"),
            ),
            operation: &packet.operations()[index],
        });
    }
    explicit.push(AuthoredEntry::Feature(&pass));
    let mixed = FrameEntries::Mixed {
        entries: &explicit,
        imports: ProgramImports::from_packet(&registry, &packet),
    };
    let mut joined = registry.clone();
    crate::contracts::CompiledOperations::take_staged_pointer_entries();
    let raster = compile_entries(
        &device,
        Checks::Contract,
        &mixed.project(),
        &views,
        &features,
        &mut joined,
    )
    .unwrap();
    assert_operation_staging(&raster, &staging.iter().rev().cloned().collect::<Vec<_>>());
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
