//! What the stock schedule re-checks of a packet that was admitted when it was compiled.
use super::*;
use crate::contracts::encode_stats::{self, EncodeStats};
use crate::operations_draw_test_support::Rig;
use crate::{FrameEntries, PassSlot};

#[test]
fn stock_compilation_does_not_validate_admitted_packet_operations_again() {
    const OPERATIONS: u32 = 6;
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut rig = Rig::with_device(device, queue);
    let operations = rig.chain(OPERATIONS, 1);
    encode_stats::take();
    let packet = rig
        .registry
        .compile_operations(&rig.device, operations)
        .unwrap();
    assert_eq!(
        encode_stats::take(),
        EncodeStats {
            operations_validated: OPERATIONS as usize,
            draws_validated: OPERATIONS as usize,
            draw_ops_fresh: OPERATIONS as usize,
            ..EncodeStats::default()
        },
        "admission validates each operation and draw once"
    );

    let entries = FrameEntries::ProgramThenFeatures {
        packet: &packet,
        registry: &rig.registry,
        passes: &[],
    };
    let raster = compile_entries(
        &rig.device,
        Checks::Contract,
        &entries.project(),
        &[],
        &[],
        &mut rig.registry.clone(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    )
    .unwrap();
    assert_eq!(raster.passes.len(), OPERATIONS as usize);
    assert_eq!(
        encode_stats::take(),
        EncodeStats::default(),
        "the schedule compiled over the admitted packet validates nothing again"
    );
}

#[test]
fn features_after_program_operations_read_the_version_the_packet_leaves() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let screen = texture(&device);
    let writer = retained_texture_writer(&device, &mut registry, &screen);
    let packet = registry.compile_operations(&device, vec![writer]).unwrap();
    let pass = declaration(PassSlot::Opaque, DESTINATION);
    let views = [
        AttachmentView::new(SOURCE, &screen)
            .unwrap()
            .with_retained_contents(),
        AttachmentView::new(DESTINATION, &texture(&device)).unwrap(),
    ];
    let mut composite = FeaturePass::new(PassSlot::Opaque);
    composite.reads.push(SOURCE);
    let features = [FeatureDeclaration {
        effects: vec![],
        passes: vec![composite],
    }];
    let entries = FrameEntries::ProgramThenFeatures {
        packet: &packet,
        registry: &registry,
        passes: std::slice::from_ref(&pass),
    };
    encode_stats::take();
    let raster = compile_entries(
        &device,
        Checks::Contract,
        &entries.project(),
        &views,
        &features,
        &mut registry.clone(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    )
    .unwrap();
    assert_eq!(encode_stats::take(), EncodeStats::default());
    let sampled = raster.sampled_views();
    assert_eq!(sampled.len(), 1);
    assert_eq!(
        sampled[0].version(),
        1,
        "the feature samples the packet's write"
    );
}

#[test]
fn a_stale_version_read_in_a_packet_is_still_refused_when_the_stock_schedule_compiles() {
    use crate::contracts::operation_validation::Accesses;
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut registry = ResourceRegistry::default();
    let source = texture(&device);
    // The texture has no contents, so no version of it can be read.
    let key = registry
        .import(
            &source,
            ResourceLifetime::FrameLocal,
            Semantic::LinearColor,
            None,
            &[],
        )
        .unwrap();
    let view = registry
        .view(key, TextureRange::single(0, 0, wgpu::TextureAspect::All), 3)
        .unwrap();
    let mut reader = compute_operation(&device, 0, [1, 1, 1]);
    reader.textures = vec![ResourceUse::read(view, UseKind::Sampled)].into();
    // Built without admission, as a packet that was valid against other versions.
    let packet = crate::contracts::CompiledOperations {
        operations: vec![reader.clone()],
        labels: std::sync::OnceLock::new(),
        accesses: std::sync::Arc::new(vec![Accesses::default()]),
        reads: Vec::new(),
        device: device.clone(),
        census: worldrunner_render_gpu::census::MemoryCensus::new(),
        staging: std::sync::OnceLock::new(),
        run: std::sync::OnceLock::new(),
    };
    let entries = FrameEntries::ProgramThenFeatures {
        packet: &packet,
        registry: &registry,
        passes: &[],
    };
    let result = compile_entries(
        &device,
        Checks::Contract,
        &entries.project(),
        &[],
        &[],
        &mut registry.clone(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    );
    let stale = matches!(
        &result,
        Err(FrameError::ResourceContract(ContractError::Pass { pass, source }))
            if *pass == reader.id
                && matches!(**source, ContractError::Producer(stale) if stale == key)
    );
    assert!(stale, "{:?}", result.err());
}
