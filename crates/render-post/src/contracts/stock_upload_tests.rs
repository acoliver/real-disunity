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
