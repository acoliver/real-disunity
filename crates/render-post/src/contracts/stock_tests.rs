use super::*;
use crate::contracts::{ResourceLifetime, Semantic, TextureCopy, TypedOperation, TypedWork};
use crate::{FrameEntries, PassEntry, PassSlot, ProgramImports};

#[path = "stock_upload_tests.rs"]
mod upload_tests;

#[path = "stock_encode_tests.rs"]
mod encode_tests;

#[path = "stock_run_tests.rs"]
mod run_tests;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SOURCE: ResourceRef = ResourceRef::new("mixed source");
const DESTINATION: ResourceRef = ResourceRef::new("mixed destination");

fn texture(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mixed schedule texture"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn declaration(slot: PassSlot, resource: ResourceRef) -> PassDeclaration {
    let mut declaration = PassDeclaration::new(slot);
    declaration.color = Some(AttachmentDeclaration {
        resource,
        format: FORMAT,
        size: [4, 4],
        samples: 1,
        read_only: false,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLUE),
        store: wgpu::StoreOp::Store,
    });
    declaration
}

fn copy_view(registry: &mut ResourceRegistry, texture: &wgpu::Texture) -> TextureCopy {
    let key = registry
        .import(
            texture,
            ResourceLifetime::FrameLocal,
            Semantic::LinearColor,
            None,
            &[],
        )
        .unwrap();
    TextureCopy::whole(
        registry
            .view(key, TextureRange::single(0, 0, wgpu::TextureAspect::All), 0)
            .unwrap(),
    )
}

#[test]
fn transfer_reads_the_declared_writer_at_its_position_and_feeds_a_declared_reader() {
    let (device, _) = crate::gpu_tests::gpu();
    let (source, destination) = (texture(&device), texture(&device));
    let mut registry = ResourceRegistry::default();
    let source_copy = copy_view(&mut registry, &source);
    let source_key = source_copy.view.allocation();
    let destination_copy = copy_view(&mut registry, &destination);
    let transfer = TypedOperation::new(
        RasterId::new(StageId::new("mixed copy", 0), 0),
        TypedWork::CopyTexture {
            source: source_copy,
            destination: destination_copy.clone(),
        },
    );
    let first = declaration(PassSlot::Opaque, SOURCE);
    let last = declaration(PassSlot::TransparentAlpha, ResourceRef::new("mixed last"));
    let views = [
        AttachmentView::new(SOURCE, &source).unwrap(),
        AttachmentView::new(DESTINATION, &destination).unwrap(),
        AttachmentView::new(last.color.as_ref().unwrap().resource, &texture(&device)).unwrap(),
    ];
    let features = [FeatureDeclaration {
        effects: vec![],
        passes: vec![FeaturePass {
            reads: vec![DESTINATION],
            ..FeaturePass::new(PassSlot::TransparentAlpha)
        }],
    }];
    let entry = AuthoredEntry::Program {
        entry: PassEntry::new(PassSlot::GameProgram),
        operation: &transfer,
    };
    let correct = [
        AuthoredEntry::Feature(&first),
        entry,
        AuthoredEntry::Feature(&last),
    ];
    let early_copy = [
        entry,
        AuthoredEntry::Feature(&first),
        AuthoredEntry::Feature(&last),
    ];
    let early_sample = [
        AuthoredEntry::Feature(&first),
        AuthoredEntry::Feature(&last),
        entry,
    ];
    let compile = |entries| {
        compile_entries(
            &device,
            Checks::Contract,
            &FrameEntries::Mixed {
                entries,
                imports: ProgramImports {
                    registry: &registry,
                    final_reads: &[],
                    original_packet: None,
                },
            }
            .project(),
            &views,
            &features,
            &mut registry.clone(),
            &worldrunner_render_gpu::census::MemoryCensus::new(),
        )
    };
    let compiled = compile(&correct).unwrap();
    assert!(matches!(
        compiled.passes.as_slice(),
        [
            StockPass::Raster(_),
            StockPass::Program(_),
            StockPass::Raster(_)
        ]
    ));
    let sampled = compiled.sampled_views();
    assert_eq!(sampled.len(), 1);
    assert_eq!(sampled[0].allocation(), destination_copy.view.allocation());
    assert_eq!(sampled[0].version(), destination_copy.view.version());
    assert!(
        matches!(
            compile(&early_copy),
            Err(FrameError::ResourceContract(ContractError::Pass { pass, source }))
                if pass == transfer.id
                    && matches!(*source, ContractError::Producer(key) if key == source_key)
        ),
        "the first transfer refuses at its authored position when its source producer follows it"
    );
    assert!(matches!(
        compile(&early_sample),
        Err(FrameError::MissingProducer(DESTINATION))
    ));
}

#[test]
fn authored_packet_upload_stages_once_for_both_recording_surfaces() {
    use crate::operations_tests::{buffer, upload};

    let (device, _) = crate::gpu_tests::gpu();
    let destination = buffer(&device, 4, wgpu::BufferUsages::COPY_DST);
    let mut registry = ResourceRegistry::default();
    let key = registry
        .import_buffer(&destination, ResourceLifetime::FrameLocal, None)
        .unwrap();
    let upload = upload(registry.buffer_view(key, 0..4, 0).unwrap(), &[1, 2, 3, 4]);
    let packet = registry.compile_operations(&device, vec![upload]).unwrap();
    assert!(packet.staging.get().is_none(), "admission only validates");
    let clear = declaration(PassSlot::Opaque, SOURCE);
    let views = [AttachmentView::new(SOURCE, &texture(&device)).unwrap()];
    let entries = [
        AuthoredEntry::Feature(&clear),
        AuthoredEntry::Program {
            entry: PassEntry::new(PassSlot::GameProgram),
            operation: &packet.operations()[0],
        },
    ];
    let mut joined = registry.clone();
    let raster = compile_entries(
        &device,
        Checks::Contract,
        &FrameEntries::Mixed {
            entries: &entries,
            imports: ProgramImports {
                registry: &registry,
                original_packet: Some(&packet),
                final_reads: &[],
            },
        }
        .project(),
        &views,
        &[],
        &mut joined,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    )
    .unwrap();
    let [_, StockPass::Program(program_index)] = raster.passes.as_slice() else {
        panic!("the program upload must follow the feature entry");
    };
    let program = &raster.programs[*program_index];
    assert!(
        packet.staging.get().is_some(),
        "authored compilation stages the upload"
    );
    assert_eq!(
        program.upload_staging().unwrap(),
        &packet
            .staged_uploads()
            .unwrap()
            .next()
            .unwrap()
            .1
            .buffer
            .resource(),
        "authored and standalone recording should share the packet upload buffer"
    );
}

fn compute_operation(device: &wgpu::Device, ordinal: u32, workgroups: [u32; 3]) -> TypedOperation {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("authored compute fixture"),
        source: wgpu::ShaderSource::Wgsl("@compute @workgroup_size(1) fn main() {}".into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        bind_group_layouts: &[],
        immediate_size: 0,
        label: Some("authored compute fixture"),
    });
    let pipeline = crate::compute_pipeline(
        device,
        crate::ComputeDescriptor {
            label: None,
            layout: &layout,
            module: &module,
            entry: "main",
            constants: &[],
        },
    );
    TypedOperation::new(
        RasterId::new(StageId::new("authored compute", 0), ordinal),
        TypedWork::Compute {
            pipeline,
            bindings: Vec::new(),
            workgroups,
        },
    )
}

#[test]
fn compiled_packet_schedules_retain_one_access_table_owner_each() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let operation = compute_operation(&device, 0, [1, 1, 1]);
    let registry = ResourceRegistry::default();
    let packet = registry
        .compile_operations(
            &device,
            (0..8)
                .map(|index| {
                    let mut operation = operation.clone();
                    operation.id.occurrence = index;
                    operation
                })
                .collect(),
        )
        .unwrap();
    let compile = || {
        let entries = FrameEntries::ProgramThenFeatures {
            packet: &packet,
            registry: &registry,
            passes: &[],
        };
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

    assert_eq!(std::sync::Arc::strong_count(&packet.accesses), 1);
    let first = compile();
    assert_eq!(
        std::sync::Arc::strong_count(&packet.accesses),
        2,
        "one compiled schedule should retain one table owner, independent of operation count"
    );
    let second = compile();
    assert_eq!(
        std::sync::Arc::strong_count(&packet.accesses),
        3,
        "overlapping compiled schedules should each retain one table owner"
    );
    drop(first);
    assert_eq!(std::sync::Arc::strong_count(&packet.accesses), 2);
    drop(second);
    assert_eq!(std::sync::Arc::strong_count(&packet.accesses), 1);
}

#[test]
fn stock_program_storage_does_not_allocate_once_per_admitted_compute_operation() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let operation = compute_operation(&device, 0, [1, 1, 1]);
    let registry = ResourceRegistry::default();
    let compile_count = |count: u32| {
        let operations = (0..count)
            .map(|index| {
                let mut operation = operation.clone();
                operation.id.occurrence = index;
                operation
            })
            .collect();
        registry
            .clone()
            .compile_operations(&device, operations)
            .unwrap()
    };
    let [small, large] = [4, 128].map(compile_count);
    let compile = |packet: &crate::contracts::CompiledOperations| {
        let entries = FrameEntries::ProgramThenFeatures {
            packet,
            registry: &registry,
            passes: &[],
        };
        let mut registry = registry.clone();
        compile_entries(
            &device,
            Checks::Contract,
            &entries.project(),
            &[],
            &[],
            &mut registry,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
        )
        .unwrap()
    };

    // Populate packet staging and other lazy paths before comparing native schedule growth.
    drop(compile(&small));
    drop(compile(&large));
    let small_allocations = allocation_counter::measure(|| drop(compile(&small))).count_total;
    let large_allocations = allocation_counter::measure(|| drop(compile(&large))).count_total;

    assert!(
        large_allocations <= small_allocations,
        "program compilation allocations should not grow per operation: small={small_allocations}, large={large_allocations}"
    );
}

#[test]
fn authored_program_schedule_accepts_checked_compute_entries() {
    let (device, queue) = crate::gpu_tests::gpu();
    let operation = compute_operation(&device, 0, [1, 1, 1]);
    let entries = [AuthoredEntry::Program {
        entry: PassEntry::new(PassSlot::GameProgram),
        operation: &operation,
    }];
    let imports_registry = ResourceRegistry::default();
    let segment = crate::ProgramSegment::new(
        &entries,
        ProgramImports {
            registry: &imports_registry,
            final_reads: &[],
            original_packet: None,
        },
    )
    .unwrap();
    let authority = crate::test_authority(&queue);
    let mut encoder = authority.begin(&device).unwrap();
    crate::encode_program_segment(&device, &mut encoder, segment).unwrap();
    encoder.finish().cancel();
}

#[test]
fn invalid_dispatch_refuses_the_whole_authored_segment_before_recording() {
    let (device, queue) = crate::gpu_tests::gpu();
    let authority = worldrunner_render_gpu::submission::SubmissionAuthority::new(queue);
    let valid = compute_operation(&device, 0, [1, 1, 1]);
    let invalid_groups = [0, 1, 1];
    let invalid = compute_operation(&device, 1, invalid_groups);
    let entries = [
        AuthoredEntry::Program {
            entry: PassEntry::new(PassSlot::GameProgram),
            operation: &valid,
        },
        AuthoredEntry::Program {
            entry: PassEntry::nth(PassSlot::GameProgram, 1),
            operation: &invalid,
        },
    ];
    let registry = ResourceRegistry::default();
    let segment = crate::ProgramSegment::new(
        &entries,
        ProgramImports {
            registry: &registry,
            original_packet: None,
            final_reads: &[],
        },
    )
    .unwrap();
    let mut frame = authority.begin(&device).unwrap();
    let reject = |frame: &mut wgpu::CommandEncoder| {
        let error = crate::encode_program_segment(&device, frame, segment).unwrap_err();
        assert!(
            matches!(error, FrameError::ResourceContract(ContractError::Pass { pass, source })
            if pass == invalid.id && matches!(*source, ContractError::Dispatch(groups) if groups == invalid_groups))
        );
    };
    #[cfg(feature = "test-support")]
    assert!(
        crate::entry_observation::observe(|| reject(&mut frame))
            .recordings
            .is_empty()
    );
    #[cfg(not(feature = "test-support"))]
    reject(&mut frame);
    frame.finish().cancel();
    assert_eq!(authority.submitted_serial(), 0);
}

#[test]
fn frozen_stock_alpha_guards_against_native_reflection_composition() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let (radiance, scene_color, diagnostic) =
        (texture(&device), texture(&device), texture(&device));
    let radiance_ref = ResourceRef::new(crate::REFLECTION_RADIANCE);
    let mut producer = declaration(PassSlot::Opaque, radiance_ref);
    producer
        .additional_colors
        .push(declaration(PassSlot::Opaque, DESTINATION).color.unwrap());
    let mut alpha = declaration(PassSlot::TransparentAlpha, DESTINATION);
    alpha.occurrence = PassEntry::STOCK_MESH_ALPHA.occurrence();
    alpha.color.as_mut().unwrap().load = AttachmentLoad::Load;
    let views = [
        AttachmentView::new(radiance_ref, &radiance).unwrap(),
        AttachmentView::new(DESTINATION, &scene_color).unwrap(),
    ];
    let mut chain = crate::PostChain::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        crate::FrameConfig::new([4, 4], FORMAT, 1),
        crate::Resources::default(),
        crate::CopyOutput::new(&device, FORMAT),
        crate::SceneDepth::Independent,
    )
    .unwrap();
    let authority = worldrunner_render_gpu::submission::SubmissionAuthority::new(queue);
    let mut encode = |late: bool, target, write_version| -> Result<(), FrameError> {
        let mut registry = ResourceRegistry::default();
        let source = native_copy_view(&mut registry, &radiance, 0);
        let destination = native_copy_view(&mut registry, target, write_version);
        let operation = TypedOperation::new(
            RasterId::new(StageId::new("mixed reflection copy", 0), 0),
            TypedWork::CopyTexture {
                source,
                destination,
            },
        );
        let mut entries = [
            AuthoredEntry::Feature(&producer),
            AuthoredEntry::Feature(&alpha),
            AuthoredEntry::Program {
                entry: PassEntry::new(PassSlot::GameProgram),
                operation: &operation,
            },
        ];
        if !late {
            entries.swap(1, 2);
        }
        let mut encoder = authority.begin(&device).unwrap();
        chain.encode_frozen(
            &device,
            &mut encoder,
            &crate::FramePlan {
                entries: FrameEntries::Mixed {
                    entries: &entries,
                    imports: ProgramImports {
                        registry: &registry,
                        original_packet: None,
                        final_reads: &[],
                    },
                },
                views: &views,
                requested: &[],
            },
            &mut [],
        )?;
        encoder.finish().cancel();
        Ok(())
    };
    encode(false, &scene_color, 1).unwrap();
    encode(true, &diagnostic, 0).unwrap();
    assert!(matches!(
        encode(true, &scene_color, 2),
        Err(FrameError::UnsupportedEffect(
            "late reflection resolve with stock mesh alpha"
        ))
    ));
}

fn native_copy_view(
    registry: &mut ResourceRegistry,
    texture: &wgpu::Texture,
    version: u32,
) -> TextureCopy {
    let key = registry
        .import(
            texture,
            ResourceLifetime::FrameLocal,
            Semantic::LinearColor,
            None,
            &[],
        )
        .unwrap();
    TextureCopy::whole(
        registry
            .view(
                key,
                TextureRange::single(0, 0, wgpu::TextureAspect::All),
                version,
            )
            .unwrap(),
    )
}

#[test]
fn frozen_resolve_allows_retained_input_with_later_declared_writer() {
    let fixture = RetainedResolve::new();
    let mut mip = declaration(PassSlot::ReflectionMip(1), fixture.radiance);
    mip.color.as_mut().unwrap().load = AttachmentLoad::Load;
    let mut passes = [
        fixture.opaque.clone(),
        fixture.resolve.clone(),
        mip,
        fixture.alpha.clone(),
    ];
    fixture
        .compile(
            FrameEntries::Declared(&passes),
            &ResourceRegistry::default(),
        )
        .unwrap();
    passes.swap(1, 2);
    fixture
        .compile(
            FrameEntries::Declared(&passes),
            &ResourceRegistry::default(),
        )
        .unwrap();
}

#[test]
fn frozen_resolve_allows_retained_input_with_later_native_writer() {
    let fixture = RetainedResolve::new();
    let mut registry = ResourceRegistry::default();
    let operation =
        retained_texture_writer(&fixture.device, &mut registry, fixture.views[1].texture());
    let entry = PassEntry::new(PassSlot::GameProgram);
    let mip = AuthoredEntry::Program {
        entry,
        operation: &operation,
    };
    let entries = [
        AuthoredEntry::Feature(&fixture.opaque),
        AuthoredEntry::Feature(&fixture.resolve),
        mip,
        AuthoredEntry::Feature(&fixture.alpha),
    ];
    let schedule = |entries| FrameEntries::Mixed {
        entries,
        imports: ProgramImports {
            registry: &registry,
            original_packet: None,
            final_reads: &[],
        },
    };
    fixture.compile(schedule(&entries), &registry).unwrap();
    let mut early = entries;
    early.swap(1, 2);
    fixture.compile(schedule(&early), &registry).unwrap();
}

fn retained_texture_writer(
    device: &wgpu::Device,
    registry: &mut ResourceRegistry,
    target: &wgpu::Texture,
) -> TypedOperation {
    let staging = texture(device);
    let source_key = registry
        .import(
            &staging,
            ResourceLifetime::FrameLocal,
            Semantic::LinearColor,
            Some(0),
            &[],
        )
        .unwrap();
    let source = TextureCopy::whole(
        registry
            .view(
                source_key,
                TextureRange::single(0, 0, wgpu::TextureAspect::All),
                0,
            )
            .unwrap(),
    );
    let key = registry
        .import(
            target,
            ResourceLifetime::FrameLocal,
            Semantic::LinearColor,
            Some(0),
            &[],
        )
        .unwrap();
    let destination = TextureCopy::whole(
        registry
            .view(key, TextureRange::single(0, 0, wgpu::TextureAspect::All), 1)
            .unwrap(),
    );
    TypedOperation::new(
        RasterId::new(StageId::new("native reflection input producer", 0), 0),
        TypedWork::CopyTexture {
            source,
            destination,
        },
    )
}

#[test]
fn frozen_stock_alpha_allows_later_native_writer_of_a_reflection_trace_input() {
    let fixture = RetainedResolve::new();
    let mut registry = ResourceRegistry::default();
    let snapshot = ResourceRef::new("opaque snapshot color");
    let view = AttachmentView::new(snapshot, &texture(&fixture.device))
        .unwrap()
        .with_retained_contents();
    let operation = retained_texture_writer(&fixture.device, &mut registry, view.texture());
    let trace = declaration(PassSlot::ReflectionTrace, fixture.radiance);
    let entries = [
        AuthoredEntry::Feature(&fixture.opaque),
        AuthoredEntry::Feature(&trace),
        AuthoredEntry::Feature(&fixture.resolve),
        AuthoredEntry::Feature(&fixture.alpha),
        AuthoredEntry::Program {
            entry: PassEntry::new(PassSlot::GameProgram),
            operation: &operation,
        },
    ];
    let [scene_color, radiance] = fixture.views;
    let features = [FeatureDeclaration {
        passes: vec![
            FeaturePass {
                reads: vec![snapshot],
                ..FeaturePass::new(PassSlot::ReflectionTrace)
            },
            FeaturePass {
                reads: vec![fixture.radiance],
                ..FeaturePass::new(PassSlot::ReflectionResolve)
            },
        ],
        effects: vec![],
    }];
    let views = [scene_color, radiance, view];
    let schedule = FrameEntries::Mixed {
        entries: &entries,
        imports: ProgramImports {
            registry: &registry,
            original_packet: None,
            final_reads: &[],
        },
    };
    let entries = schedule.project();
    crate::frame::validate_stock_order(entries.passes(), &features).unwrap();
    compile_entries(
        &fixture.device,
        Checks::Contract,
        &entries,
        &views,
        &features,
        &mut registry.clone(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    )
    .unwrap();
}

struct RetainedResolve {
    device: wgpu::Device,
    views: [AttachmentView; 2],
    opaque: PassDeclaration,
    resolve: PassDeclaration,
    alpha: PassDeclaration,
    radiance: ResourceRef,
}

impl RetainedResolve {
    fn new() -> Self {
        let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let radiance = ResourceRef::new(crate::REFLECTION_RADIANCE);
        let opaque = declaration(PassSlot::Opaque, DESTINATION);
        let resolve = declaration(PassSlot::ReflectionResolve, DESTINATION);
        let mut alpha = declaration(PassSlot::TransparentAlpha, DESTINATION);
        alpha.occurrence = PassEntry::STOCK_MESH_ALPHA.occurrence();
        alpha.color.as_mut().unwrap().load = AttachmentLoad::Load;
        let views = [
            AttachmentView::new(DESTINATION, &texture(&device)).unwrap(),
            AttachmentView::new(radiance, &texture(&device))
                .unwrap()
                .with_retained_contents(),
        ];
        Self {
            device,
            views,
            opaque,
            resolve,
            alpha,
            radiance,
        }
    }

    fn compile(
        &self,
        entries: FrameEntries<'_>,
        registry: &ResourceRegistry,
    ) -> Result<StockRaster, FrameError> {
        let mut resolve = FeaturePass::new(PassSlot::ReflectionResolve);
        resolve.reads.push(self.radiance);
        compile_entries(
            &self.device,
            Checks::Contract,
            &entries.project(),
            &self.views,
            &[FeatureDeclaration {
                effects: vec![],
                passes: vec![resolve],
            }],
            &mut registry.clone(),
            &worldrunner_render_gpu::census::MemoryCensus::new(),
        )
    }
}

#[path = "stock_projection_tests.rs"]
mod projection_tests;

#[test]
fn stock_packet_validation_does_not_revisit_superseded_or_unrelated_buffer_writes() {
    use crate::contracts::buffers::take_version_visits;
    use crate::operations_tests::buffer;

    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut observed = Vec::new();
    for count in [64_u32, 128] {
        for overwrite in [false, true] {
            let mut registry = ResourceRegistry::default();
            let mut operations = Vec::new();
            let mut previous = None;
            for index in 0..count {
                let (key, version) = match previous {
                    Some(key) if overwrite => (key, index + 1),
                    _ => {
                        let target = buffer(&device, 16, wgpu::BufferUsages::COPY_DST);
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
            let screen = texture(&device);
            operations.push(retained_texture_writer(&device, &mut registry, &screen));
            let packet = registry.compile_operations(&device, operations).unwrap();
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
                AttachmentView::new(DESTINATION, &texture(&device)).unwrap(),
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
                &device,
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
            observed.push((uploads, overwrite, visits));
        }
    }
    assert!(
        observed
            .iter()
            .all(|&(uploads, _, visits)| visits <= 2 * uploads),
        "buffer version visits per (uploads, overwrite, visits): {observed:?}"
    );
}
