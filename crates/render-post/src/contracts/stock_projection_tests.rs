use super::*;

const OUTPUT: ResourceRef = ResourceRef::new("projection output");

struct ProjectionObserver<'a> {
    expected: &'a [PassDeclaration],
    sampled_copy: Option<PassEntry>,
    draw: Option<crate::CopySource>,
}

impl crate::PreparedFeature for ProjectionObserver<'_> {
    fn prepare(&mut self, context: &mut crate::PrepareContext<'_>) -> Result<(), FrameError> {
        assert_eq!(context.passes(), self.expected);
        if let Some(entry) = self.sampled_copy {
            let [read] = context.sampled_reads(entry)? else {
                panic!("the second feature pass should sample the program copy");
            };
            assert_eq!(read.resource(), DESTINATION);
            assert_eq!(read.version(), 0);
        } else {
            assert!(
                std::ptr::eq(context.passes(), self.expected),
                "declared-only preparation should borrow the caller's slice"
            );
        }
        Ok(())
    }

    fn draw(&self, _: &crate::DrawContext, pass: &mut wgpu::RenderPass<'_>) -> crate::DrawRecord {
        self.draw.as_ref().unwrap().record(pass);
        crate::DrawRecord::none()
    }
}

fn projection_chain(device: &wgpu::Device) -> crate::PostChain<crate::CopyOutput> {
    crate::PostChain::new(
        device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        crate::FrameConfig::new([4, 4], FORMAT, 1),
        crate::Resources::default(),
        crate::CopyOutput::new(device, FORMAT),
        crate::SceneDepth::Independent,
    )
    .unwrap()
}

#[test]
fn feature_projection_borrows_the_declared_slice_through_preparation() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let passes = [declaration(PassSlot::Opaque, SOURCE)];
    let views = [AttachmentView::new(SOURCE, &texture(&device)).unwrap()];
    let mut observer = ProjectionObserver {
        expected: &passes,
        sampled_copy: None,
        draw: None,
    };
    let authority = crate::test_authority(&queue);
    let mut encoder = authority.begin(&device).unwrap();
    let before = FrameEntries::mixed_projection_count();
    projection_chain(&device)
        .encode_geometry(
            &device,
            &mut encoder,
            &crate::FramePlan {
                entries: FrameEntries::Declared(&passes),
                views: &views,
                requested: &[],
            },
            &mut [crate::BorrowedFeature {
                declaration: FeatureDeclaration {
                    effects: vec![],
                    passes: vec![],
                },
                prepared: &mut observer,
            }],
        )
        .unwrap();
    assert_eq!(FrameEntries::mixed_projection_count(), before);
    encoder.finish().cancel();
}

#[test]
fn projection_readback(device: &wgpu::Device) -> crate::Readback {
    crate::Readback::new(
        device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        crate::FrameConfig::new([4, 4], FORMAT, 1),
        4096,
    )
    .unwrap()
}

fn feature_projection_is_built_once_per_mixed_encode_in_authored_order() {
    let (device, queue) = crate::gpu_tests::gpu();
    let authority = crate::test_authority(&queue);
    let (source, destination) = (texture(&device), texture(&device));
    let mut first = declaration(PassSlot::Opaque, SOURCE);
    first.occurrence = 1;
    let output = texture(&device);
    let mut last = declaration(PassSlot::Opaque, OUTPUT);
    last.color.as_mut().unwrap().load = AttachmentLoad::ClearColor(wgpu::Color::RED);
    let passes = [first, last];
    let views = [
        AttachmentView::new(SOURCE, &source).unwrap(),
        AttachmentView::new(DESTINATION, &destination).unwrap(),
        AttachmentView::new(OUTPUT, &output).unwrap(),
    ];
    let mut registry = ResourceRegistry::default();
    let copy = TypedOperation::new(
        RasterId::new(StageId::new("projection copy", 0), 0),
        TypedWork::CopyTexture {
            source: native_copy_view(&mut registry, &source, 0),
            destination: native_copy_view(&mut registry, &destination, 0),
        },
    );
    let entries = [
        AuthoredEntry::Feature(&passes[0]),
        AuthoredEntry::Program {
            entry: PassEntry::new(PassSlot::GameProgram),
            operation: &copy,
        },
        AuthoredEntry::Feature(&passes[1]),
    ];
    let plan = crate::FramePlan {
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
    };
    let mut observer = ProjectionObserver {
        expected: &passes,
        sampled_copy: Some(passes[1].entry()),
        draw: Some(
            crate::CopyOutput::new(&device, FORMAT)
                .source(&device, &views[1])
                .unwrap(),
        ),
    };
    let mut chain = projection_chain(&device);
    let mut counts = Vec::new();
    let mut readback = projection_readback(&device);
    for prefixed in [false, true] {
        let mut encoder = authority.begin(&device).unwrap();
        if prefixed {
            let prefix = crate::FramePlan {
                entries: FrameEntries::Declared(&passes[..1]),
                views: &views[..1],
                requested: &[],
            };
            chain
                .encode_geometry_prefix(&device, &mut encoder, &prefix, &mut [])
                .unwrap();
        }
        let before = FrameEntries::mixed_projection_count();
        chain
            .encode_frozen(
                &device,
                &mut encoder,
                &plan,
                &mut [crate::BorrowedFeature {
                    declaration: FeatureDeclaration {
                        effects: vec![],
                        passes: vec![FeaturePass {
                            reads: vec![DESTINATION],
                            color_format: Some(FORMAT),
                            ..FeaturePass::new(PassSlot::Opaque)
                        }],
                    },
                    prepared: &mut observer,
                }],
            )
            .unwrap();
        counts.push(FrameEntries::mixed_projection_count() - before);
        encoder.finish().submit().unwrap().index().unwrap();
        assert_eq!(
            readback.read(&device, &authority, &output).unwrap(),
            [0, 0, 255, 255].repeat(16)
        );
    }
    assert_eq!(
        counts,
        [1, 1],
        "one projection for each mixed encode, with or without a completed prefix"
    );
}
