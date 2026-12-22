//! CPU-only coverage of labels retained across compiled capture segments.
use crate::contracts::{RasterId, ResourceRegistry, TypedOperation, TypedWork};
use crate::{AuthoredEntry, PassEntry, PassId, PassSlot, ProgramImports, ProgramSegment, StageId};

#[test]
fn capture_segments_retain_their_compute_labels_and_occurrences() {
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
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
    let operations = [0, 1].map(|occurrence| {
        TypedOperation::new(
            RasterId::new(StageId::new("compute", 2), occurrence),
            TypedWork::Compute {
                pipeline: pipeline.clone(),
                bindings: Vec::new(),
                workgroups: [1; 3],
            },
        )
    });
    let registry = ResourceRegistry::default();
    let capture = registry
        .compile_capture(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            operations[..1].to_vec(),
            operations[1..].to_vec(),
            &[],
        )
        .unwrap();
    for (segment, operation) in [capture.prefix(), capture.suffix()]
        .into_iter()
        .zip(&operations)
    {
        assert!(
            segment.labels.get().is_none(),
            "operation labels should stay lazy"
        );
        let id = PassId::Operation(operation.id);
        for _ in 0..2 {
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            segment
                .encode_checked(&registry, &mut encoder, None)
                .unwrap();
            encoder.finish();
        }
        let labels = segment.labels.get().unwrap();
        assert_eq!(labels.as_slice(), [format!("{id:?}")]);
        assert_eq!(labels[0], id.to_string());
        assert_eq!(labels[0], id.encoder_label().as_ref());
    }
    assert_ne!(capture.prefix().labels.get(), capture.suffix().labels.get());
}

#[test]
fn authored_program_encode_keeps_operation_labels_lazy_until_direct_encode() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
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
    let operation = TypedOperation::new(
        RasterId::new(StageId::new("authored compute", 0), 0),
        TypedWork::Compute {
            pipeline,
            bindings: Vec::new(),
            workgroups: [1; 3],
        },
    );
    let registry = ResourceRegistry::default();
    let packet = registry
        .compile_operations(&device, vec![operation])
        .unwrap();
    let entries = [AuthoredEntry::Program {
        entry: PassEntry::new(PassSlot::GameProgram),
        operation: &packet.operations()[0],
    }];
    let segment =
        ProgramSegment::new(&entries, ProgramImports::from_packet(&registry, &packet)).unwrap();

    let authority = crate::test_authority(&queue);
    let mut authored_encoder = authority.begin(&device).unwrap();
    crate::encode_program_segment(&device, &mut authored_encoder, segment).unwrap();
    authored_encoder.finish().cancel();
    assert!(
        packet.labels.get().is_none(),
        "authored encoding should leave operation labels lazy"
    );

    let mut direct_encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    packet
        .encode_checked(&registry, &mut direct_encoder, None)
        .unwrap();
    direct_encoder.finish();
    let labels = packet.labels.get().unwrap();
    let id = PassId::Operation(packet.operations()[0].id);
    assert_eq!(labels.as_slice(), [format!("{id:?}")]);
    assert_eq!(labels[0], id.to_string());
    assert_eq!(labels[0], id.encoder_label().as_ref());
}

#[test]
fn authored_program_encode_requires_a_submission_transaction() {
    use worldrunner_render_gpu::submission::TransactionError;

    let (device, _) = crate::gpu_tests::gpu();
    let registry = ResourceRegistry::default();
    let segment = ProgramSegment::new(
        &[],
        ProgramImports {
            registry: &registry,
            final_reads: &[],
            original_packet: None,
        },
    )
    .unwrap();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    assert!(matches!(
        crate::encode_program_segment(&device, &mut encoder, segment),
        Err(crate::FrameError::Transaction(TransactionError::Missing))
    ));
}
