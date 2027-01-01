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

fn projection_readback(device: &wgpu::Device) -> crate::Readback {
    crate::Readback::new(
        device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        crate::FrameConfig::new([4, 4], FORMAT, 1),
        4096,
    )
    .unwrap()
}

struct ProjectionRuns<'a> {
    device: &'a wgpu::Device,
    authority: &'a worldrunner_render_gpu::submission::SubmissionAuthority,
    chain: &'a mut crate::PostChain<crate::CopyOutput>,
    passes: &'a [PassDeclaration; 2],
    views: &'a [AttachmentView; 3],
    plan: &'a crate::FramePlan<'a>,
    observer: &'a mut ProjectionObserver<'a>,
    output: &'a wgpu::Texture,
    readback: &'a mut crate::Readback,
}

impl ProjectionRuns<'_> {
    fn encode_both(&mut self) -> [usize; 2] {
        let mut counts = [0; 2];
        for (index, prefixed) in [false, true].into_iter().enumerate() {
            let mut encoder = self.authority.begin(self.device).unwrap();
            if prefixed {
                let prefix = crate::FramePlan {
                    entries: FrameEntries::Declared(&self.passes[..1]),
                    views: &self.views[..1],
                    requested: &[],
                };
                self.chain
                    .encode_geometry_prefix(self.device, &mut encoder, &prefix, &mut [])
                    .unwrap();
            }
            let before = FrameEntries::mixed_projection_count();
            self.chain
                .encode_frozen(
                    self.device,
                    &mut encoder,
                    self.plan,
                    &mut [crate::BorrowedFeature {
                        declaration: FeatureDeclaration {
                            effects: vec![],
                            passes: vec![FeaturePass {
                                reads: vec![DESTINATION],
                                color_format: Some(FORMAT),
                                ..FeaturePass::new(PassSlot::Opaque)
                            }],
                        },
                        prepared: self.observer,
                    }],
                )
                .unwrap();
            counts[index] = FrameEntries::mixed_projection_count() - before;
            encoder.finish().submit().unwrap().index().unwrap();
            assert_eq!(
                self.readback
                    .read(self.device, self.authority, self.output)
                    .unwrap(),
                [0, 0, 255, 255].repeat(16)
            );
        }
        counts
    }
}

fn mixed_projection_plan<'a>(
    entries: &'a [AuthoredEntry<'a>],
    registry: &'a ResourceRegistry,
    views: &'a [AttachmentView; 3],
) -> crate::FramePlan<'a> {
    crate::FramePlan {
        entries: FrameEntries::Mixed {
            entries,
            imports: ProgramImports {
                registry,
                original_packet: None,
                final_reads: &[],
            },
        },
        views,
        requested: &[],
    }
}

#[test]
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
    let plan = mixed_projection_plan(&entries, &registry, &views);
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
    let mut readback = projection_readback(&device);
    let mut run = ProjectionRuns {
        device: &device,
        authority: &authority,
        chain: &mut chain,
        passes: &passes,
        views: &views,
        plan: &plan,
        observer: &mut observer,
        output: &output,
        readback: &mut readback,
    };
    assert_eq!(
        run.encode_both(),
        [1, 1],
        "one projection for each mixed encode, with or without a completed prefix"
    );
}

/// An unrelated program precedes the one that writes the scene colour. Counting it as a feature
/// would place the write after the Final pass and refuse the first schedule.
#[test]
fn a_native_scene_write_is_placed_by_the_features_before_it_in_a_mixed_schedule() {
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let (source, scene, unrelated) = (texture(&device), texture(&device), texture(&device));
    let views = [AttachmentView::new(DESTINATION, &scene).unwrap()];
    let opaque = declaration(PassSlot::Opaque, DESTINATION);
    let mut last =
        crate::game_pass_test_support::declaration("final-output", 1, crate::FrameState::Final);
    last.color = declaration(PassSlot::Opaque, DESTINATION).color;
    last.color.as_mut().unwrap().load = AttachmentLoad::Load;
    let program = PassEntry::nth(PassSlot::GameProgram, 9);

    let compile = |after_final: bool| {
        let mut registry = ResourceRegistry::default();
        let key = registry
            .import(
                &source,
                ResourceLifetime::FrameLocal,
                Semantic::LinearColor,
                Some(0),
                &[],
            )
            .unwrap();
        let range = TextureRange::single(0, 0, wgpu::TextureAspect::All);
        let from = TextureCopy::whole(registry.view(key, range, 0).unwrap());
        // Each feature before the write leaves one version of the scene colour.
        let version = if after_final { 2 } else { 1 };
        let copy = |stage, destination| {
            TypedOperation::new(
                RasterId::new(StageId::new("scene colour position", stage), 0),
                TypedWork::CopyTexture {
                    source: from.clone(),
                    destination,
                },
            )
        };
        let disjoint = copy(0, native_copy_view(&mut registry, &unrelated, 0));
        let write = copy(1, native_copy_view(&mut registry, &scene, version));
        let mut entries = vec![
            AuthoredEntry::Feature(&opaque),
            AuthoredEntry::Program {
                entry: PassEntry::nth(PassSlot::GameProgram, 8),
                operation: &disjoint,
            },
            AuthoredEntry::Program {
                entry: program,
                operation: &write,
            },
        ];
        let position = if after_final { 1 } else { entries.len() };
        entries.insert(position, AuthoredEntry::Feature(&last));
        compile_entries(
            &device,
            Checks::StockOrder,
            &FrameEntries::Mixed {
                entries: &entries,
                imports: ProgramImports {
                    registry: &registry,
                    original_packet: None,
                    final_reads: &[],
                },
            }
            .project(),
            &views,
            &[],
            &mut registry.clone(),
            &worldrunner_render_gpu::census::MemoryCensus::new(),
        )
        .map(|_| ())
    };
    compile(false).unwrap();
    let refused = compile(true);
    assert!(
        matches!(
            &refused,
            Err(FrameError::StockOrder { pass, needs })
                if *pass == last.entry() && *needs == program
        ),
        "got {refused:?}"
    );
}
