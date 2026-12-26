use super::*;

fn stock_validation_packet(
    device: &wgpu::Device,
    count: u32,
    overwrite: bool,
) -> (
    ResourceRegistry,
    crate::contracts::CompiledOperations,
    wgpu::Texture,
) {
    use crate::operations_tests::buffer;

    let mut registry = ResourceRegistry::default();
    let mut operations = Vec::new();
    let mut previous = None;
    for index in 0..count {
        let (key, version) = match previous {
            Some(key) if overwrite => (key, index + 1),
            _ => {
                let target = buffer(device, 16, wgpu::BufferUsages::COPY_DST);
                let key = registry
                    .import_buffer(&target, ResourceLifetime::FrameLocal, None)
                    .unwrap();
                previous = Some(key);
                (key, 1)
            }
        };
        operations.push(TypedOperation::new(
            RasterId::new(StageId::new("offscreen constants", 0), index),
            TypedWork::Upload {
                destination: registry.buffer_view(key, 0..16, version).unwrap(),
                bytes: vec![0; 16],
            },
        ));
    }
    let screen = texture(device);
    operations.push(retained_texture_writer(device, &mut registry, &screen));
    let packet = registry.compile_operations(device, operations).unwrap();
    (registry, packet, screen)
}

fn measure_stock_packet_validation(
    device: &wgpu::Device,
    count: u32,
    overwrite: bool,
) -> (usize, bool, usize) {
    use crate::contracts::buffers::take_version_visits;

    let (registry, packet, screen) = stock_validation_packet(device, count, overwrite);
    let passes = [declaration(PassSlot::Opaque, DESTINATION)];
    let entries = FrameEntries::ProgramThenFeatures {
        packet: &packet,
        registry: &registry,
        passes: &passes,
    };
    let views = [
        AttachmentView::new(SOURCE, &screen)
            .unwrap()
            .with_retained_contents(),
        AttachmentView::new(DESTINATION, &texture(device)).unwrap(),
    ];
    let mut composite = FeaturePass::new(PassSlot::Opaque);
    composite.reads.push(SOURCE);
    let features = [FeatureDeclaration {
        effects: vec![],
        passes: vec![composite],
    }];
    let mut joined = registry.clone();
    // Measure stock validation separately from packet admission.
    take_version_visits();
    let raster = compile_entries(
        device,
        Checks::Contract,
        &entries.project(),
        &views,
        &features,
        &mut joined,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    )
    .unwrap();
    let visits = take_version_visits();
    let uploads = packet.operations().len() - 1;
    assert_eq!(raster.passes.len(), uploads + 2);
    assert_eq!(packet.staged_uploads().unwrap().count(), uploads);
    let sampled = raster.sampled_views();
    assert_eq!(sampled.len(), 1);
    assert_eq!(sampled[0].version(), 1, "sample this frame's writer");
    (uploads, overwrite, visits)
}

#[test]
fn stock_packet_validation_does_not_revisit_superseded_or_unrelated_buffer_writes() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut observed = Vec::new();
    for count in [64_u32, 128] {
        for overwrite in [false, true] {
            observed.push(measure_stock_packet_validation(&device, count, overwrite));
        }
    }
    assert!(
        observed
            .iter()
            .all(|&(uploads, _, visits)| visits <= 2 * uploads),
        "buffer version visits per (uploads, overwrite, visits): {observed:?}"
    );
}
