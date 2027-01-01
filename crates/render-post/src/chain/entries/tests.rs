use super::{STAMP_RESERVATION, record_schedule};
use crate::contracts::{CompiledOperations, RasterId, ResourceRegistry, TypedOperation, TypedWork};
use crate::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, AuthoredEntry, BorrowedFeature,
    CopyOutput, DrawContext, DrawRecord, DrawRecords, FrameConfig, FrameEntries, FrameError,
    FramePlan, PassDeclaration, PassEntry, PassId, PassSlot, PassTimer, PostChain, PrepareContext,
    PreparedFeature, ProgramImports, ProgramSegment, ResourceRef, Resources, SceneDepth, StageId,
    TimingMode,
};
use std::sync::atomic::{AtomicUsize, Ordering};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

fn packet(device: &wgpu::Device, registry: &ResourceRegistry, count: u32) -> CompiledOperations {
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
    let operations = (0..count)
        .map(|ordinal| {
            TypedOperation::new(
                RasterId::new(StageId::new("scratch test", 0), ordinal),
                TypedWork::Compute {
                    pipeline: pipeline.clone(),
                    bindings: vec![],
                    workgroups: [1; 3],
                },
            )
        })
        .collect();
    registry.compile_operations(device, operations).unwrap()
}

fn noop() -> (wgpu::Device, wgpu::Queue) {
    wgpu::Device::noop(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::TIMESTAMP_QUERY,
        ..wgpu::DeviceDescriptor::default()
    })
}

fn feature(
    device: &wgpu::Device,
    name: &'static str,
    occurrence: u32,
) -> (PassDeclaration, AttachmentView) {
    let resource = ResourceRef::new(name);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(name),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let mut pass = PassDeclaration::nth(PassSlot::Opaque, occurrence);
    pass.color = Some(AttachmentDeclaration {
        resource,
        format: FORMAT,
        size: [4, 4],
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLUE),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    (pass, AttachmentView::new(resource, &texture).unwrap())
}

fn program(packet: &CompiledOperations) -> AuthoredEntry<'_> {
    AuthoredEntry::Program {
        entry: PassEntry::nth(PassSlot::GameProgram, 7),
        operation: &packet.operations()[0],
    }
}

#[test]
fn mixed_schedule_reserves_stamps_only_for_an_active_frame_and_skips_the_prefix() {
    let (device, queue) = noop();
    let authority = crate::test_authority(&queue);
    let (prefix, prefix_view) = feature(&device, "prefix", 0);
    let (suffix, suffix_view) = feature(&device, "suffix", 1);
    let views = [prefix_view, suffix_view];
    let registry = ResourceRegistry::default();
    let packet = packet(&device, &registry, 1);
    let entries = [
        AuthoredEntry::Feature(&prefix),
        program(&packet),
        AuthoredEntry::Feature(&suffix),
    ];
    let plan = FramePlan {
        entries: FrameEntries::Mixed {
            entries: &entries,
            imports: ProgramImports::from_packet(&registry, &packet),
        },
        views: &views,
        requested: &[],
    };
    let mut chain = PostChain::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([4, 4], FORMAT, 1),
        Resources::default(),
        CopyOutput::new(&device, FORMAT),
        SceneDepth::Independent,
    )
    .unwrap();
    chain
        .configure_timing(&device, &authority, TimingMode::Required)
        .unwrap();

    record_active_mixed_schedule(
        &device,
        &authority,
        &mut chain,
        ActiveMixedSchedule {
            prefix: &prefix,
            views: &views,
            plan: &plan,
            expected_ids: [
                PassId::Geometry(entries[1].entry()),
                PassId::Geometry(suffix.entry()),
            ],
        },
    );

    let mut encoder = authority.begin(&device).unwrap();
    STAMP_RESERVATION.set((0, 0));
    chain
        .encode_geometry(&device, &mut encoder, &plan, &mut [])
        .unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    assert_eq!(
        STAMP_RESERVATION.get(),
        (0, 0),
        "inactive frame: stamp visits and capacity"
    );
}

#[derive(Clone, Copy)]
struct ActiveMixedSchedule<'a> {
    prefix: &'a PassDeclaration,
    views: &'a [AttachmentView],
    plan: &'a FramePlan<'a>,
    expected_ids: [PassId; 2],
}

fn record_active_mixed_schedule(
    device: &wgpu::Device,
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    chain: &mut PostChain<CopyOutput>,
    schedule: ActiveMixedSchedule<'_>,
) {
    let ActiveMixedSchedule {
        prefix,
        views,
        plan,
        expected_ids,
    } = schedule;
    let mut encoder = authority.begin(device).unwrap();
    chain
        .encode_geometry_prefix(
            device,
            &mut encoder,
            &FramePlan {
                entries: FrameEntries::Declared(std::slice::from_ref(prefix)),
                views: &views[..1],
                requested: &[],
            },
            &mut [],
        )
        .unwrap();
    chain.begin_timing(1).unwrap();
    chain
        .encode_geometry(device, &mut encoder, plan, &mut [])
        .unwrap();
    chain.finish_timing(&mut encoder).unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    let frames = crate::timing_test_support::take_frames(device, 1, || chain.take_timings());
    let ids: Vec<_> = frames[0].passes.iter().map(|pass| pass.pass_id).collect();
    assert_eq!(ids, expected_ids);
    assert_eq!(chain.dropped_timing_frames(), 0);
}

#[test]
fn standalone_segment_has_no_stamp_reservation() {
    let (device, queue) = noop();
    let registry = ResourceRegistry::default();
    let packet = packet(&device, &registry, 1);
    let entries = [program(&packet)];
    let segment =
        ProgramSegment::new(&entries, ProgramImports::from_packet(&registry, &packet)).unwrap();
    let authority = crate::test_authority(&queue);
    let mut encoder = authority.begin(&device).unwrap();
    STAMP_RESERVATION.set((0, 0));
    super::encode_program_segment(&device, &mut encoder, segment).unwrap();
    encoder.finish().submit().unwrap().index().unwrap();
    assert_eq!(
        STAMP_RESERVATION.get(),
        (0, 0),
        "standalone segment: stamp visits and capacity"
    );
}

#[test]
fn mixed_schedule_reserves_through_overflow_before_an_early_recording_refusal() {
    const TIMESTAMP_PAIRS: u32 = 1024;
    let (device, queue) = noop();
    let authority = crate::test_authority(&queue);
    let registry = ResourceRegistry::default();
    let packet = packet(&device, &registry, 1);
    let (prefix, prefix_view) = feature(&device, "completed", 0);
    let (suffix, suffix_view) = feature(&device, "refusal", 1);
    let entries = [
        AuthoredEntry::Feature(&prefix),
        AuthoredEntry::Feature(&suffix),
        program(&packet),
    ];
    let schedule = FrameEntries::Mixed {
        entries: &entries,
        imports: ProgramImports::from_packet(&registry, &packet),
    };
    let raster = crate::contracts::stock::compile_entries(
        &device,
        crate::chain::Checks::Contract,
        &schedule.project(),
        &[prefix_view, suffix_view],
        &[],
        &mut registry.clone(),
        &worldrunner_render_gpu::census::MemoryCensus::new(),
    )
    .unwrap();
    let mut timer = PassTimer::new(&device, &authority, TimingMode::Required).unwrap();
    let mut encoder = authority.begin(&device).unwrap();
    timer.begin_frame(1);
    for _ in 1..TIMESTAMP_PAIRS {
        assert!(timer.stamp(PassId::Resolve).is_some());
    }
    let refusal = FrameError::UnsupportedEffect("recording refusal");
    STAMP_RESERVATION.set((0, 0));
    let result = record_schedule(
        schedule,
        &raster,
        &mut encoder,
        &[prefix.entry()],
        Some(&mut timer),
        |index, declaration, _, stamp| {
            assert_eq!((index, declaration.entry()), (1, suffix.entry()));
            let (visits, _) = STAMP_RESERVATION.get();
            assert_eq!(visits, entries.len(), "reservation precedes recording");
            assert_eq!(
                stamp.unwrap().render().beginning_of_pass_write_index,
                Some(2 * (TIMESTAMP_PAIRS - 1))
            );
            Err(refusal.clone())
        },
    );
    assert_eq!(result, Err(refusal));
    timer.finish_frame(&mut encoder);
    assert_eq!(
        timer.dropped_frames(),
        1,
        "the later program overflowed the active sample"
    );
    encoder.finish().cancel();
}

#[test]
fn identity_scratch_scales_with_features_while_mixed_checks_all_entries() {
    let (device, _) = noop();
    let registry = ResourceRegistry::default();
    let passes = [
        PassDeclaration::new(PassSlot::Opaque),
        PassDeclaration::nth(PassSlot::Opaque, 1),
    ];
    let [small, large] = [1, 128].map(|count| {
        let packet = packet(&device, &registry, count);
        let schedule = FrameEntries::ProgramThenFeatures {
            packet: &packet,
            registry: &registry,
            passes: &passes,
        };
        let generated = allocation_counter::measure(|| schedule.validate_identities().unwrap());
        let entries: Vec<_> = schedule.ordered().collect();
        let mixed = FrameEntries::Mixed {
            entries: &entries,
            imports: ProgramImports::from_packet(&registry, &packet),
        };
        let explicit = allocation_counter::measure(|| mixed.validate_identities().unwrap());
        (generated.bytes_total, explicit.bytes_total)
    });
    assert!(
        large.1 > small.1,
        "Mixed validation must check all explicit identities"
    );
    assert_eq!(
        large.0, small.0,
        "generated program count must not grow identity scratch"
    );
}

#[test]
fn identity_errors_keep_slot_rules_and_authored_order() {
    let (device, _) = noop();
    let registry = ResourceRegistry::default();
    let packet = packet(&device, &registry, 1);
    let opaque = PassDeclaration::new(PassSlot::Opaque);
    let bad_slot = PassDeclaration::new(PassSlot::GameProgram);
    let generated = |passes: &[PassDeclaration]| {
        FrameEntries::ProgramThenFeatures {
            packet: &packet,
            registry: &registry,
            passes,
        }
        .validate_identities()
    };
    assert_eq!(
        generated(&[opaque.clone(), opaque.clone(), bad_slot.clone()]),
        Err(FrameError::DuplicatePass(opaque.entry()))
    );
    assert_eq!(
        generated(&[opaque.clone(), bad_slot.clone(), opaque.clone()]),
        Err(FrameError::AttachmentContract(bad_slot.entry()))
    );
    let native = program(&packet);
    let mixed = |entries: &[AuthoredEntry<'_>]| {
        FrameEntries::Mixed {
            entries,
            imports: ProgramImports::from_packet(&registry, &packet),
        }
        .validate_identities()
    };
    assert_eq!(
        mixed(&[native, AuthoredEntry::Feature(&opaque), native]),
        Err(FrameError::DuplicatePass(native.entry()))
    );
    assert_eq!(
        mixed(&[AuthoredEntry::Program {
            entry: opaque.entry(),
            operation: &packet.operations()[0]
        }]),
        Err(FrameError::AttachmentContract(opaque.entry()))
    );
    assert_eq!(
        mixed(&[AuthoredEntry::Feature(&bad_slot)]),
        Err(FrameError::AttachmentContract(bad_slot.entry()))
    );
}

mod pass_joins;

mod replayed_lists {
    use super::*;
    use crate::contracts::encode_stats::{self, EncodeStats};
    use crate::operations_draw_test_support::Rig;
    use std::time::{Duration, Instant};

    const LISTS: u32 = 500;
    const DRAWS: usize = 4;

    fn rig() -> (Rig, wgpu::Queue) {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        (Rig::with_device(device.clone(), queue.clone()), queue)
    }

    /// Admits a packet of draw lists once, then encodes its schedule through the chain once per
    /// update.
    #[test]
    fn program_lists_are_validated_once_and_replayed_as_bundles_on_the_chain_path() {
        let (mut rig, queue) = rig();
        let authority = crate::test_authority(&queue);
        let mut chain = PostChain::new(
            &rig.device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new([4, 4], FORMAT, 1),
            Resources::default(),
            CopyOutput::new(&rig.device, FORMAT),
            SceneDepth::Independent,
        )
        .unwrap();
        let operations = rig.chain(8, DRAWS);
        let packet = rig
            .registry
            .compile_operations(&rig.device, operations)
            .unwrap();
        let plan = FramePlan {
            entries: FrameEntries::ProgramThenFeatures {
                packet: &packet,
                registry: &rig.registry,
                passes: &[],
            },
            views: &[],
            requested: &[],
        };
        let mut updates = Vec::new();
        for _ in 0..3 {
            let mut encoder = authority.begin(&rig.device).unwrap();
            encode_stats::take();
            chain
                .encode_geometry(&rig.device, &mut encoder, &plan, &mut [])
                .unwrap();
            updates.push(encode_stats::take());
            encoder.finish().cancel();
        }
        assert_eq!(
            updates,
            [
                EncodeStats {
                    draws_recorded: 8 * DRAWS,
                    passes_begun: 8,
                    passes_joinable: 7,
                    ..EncodeStats::default()
                },
                EncodeStats {
                    bundles_built: 8,
                    bundles_executed: 8,
                    passes_begun: 8,
                    passes_joinable: 7,
                    ..EncodeStats::default()
                },
                EncodeStats {
                    bundles_executed: 8,
                    passes_begun: 8,
                    passes_joinable: 7,
                    ..EncodeStats::default()
                },
            ],
            "nothing is validated at encode, and from the second update the lists replay bundles"
        );
    }

    #[test]
    fn encode_times_cover_admit_prepare_record_and_finish() {
        use crate::contracts::encode_times::{self, EncodeTimes};

        let (mut rig, queue) = rig();
        let authority = crate::test_authority(&queue);
        let mut chain = PostChain::new(
            &rig.device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new([4, 4], FORMAT, 1),
            Resources::default(),
            CopyOutput::new(&rig.device, FORMAT),
            SceneDepth::Independent,
        )
        .unwrap();
        let operations = rig.chain(8, DRAWS);
        let packet = rig
            .registry
            .compile_operations(&rig.device, operations)
            .unwrap();
        let plan = FramePlan {
            entries: FrameEntries::ProgramThenFeatures {
                packet: &packet,
                registry: &rig.registry,
                passes: &[],
            },
            views: &[],
            requested: &[],
        };
        encode_times::take();
        encode_times::set_enabled(true);
        let mut encoder = authority.begin(&rig.device).unwrap();
        chain
            .encode_geometry(&rig.device, &mut encoder, &plan, &mut [])
            .unwrap();
        encoder.finish().cancel();
        let times = encode_times::take();
        encode_times::set_enabled(false);

        assert!(times.admit > 0);
        assert!(times.prepare > 0);
        assert!(times.record > 0);
        assert!(times.finish > 0);
        assert!(times.pass_begin > 0);
        assert!(times.pass_draws > 0);
        assert!(times.pass_end > 0);
        assert!(times.pass_begin + times.pass_draws + times.pass_end <= times.record);
        assert_eq!(encode_times::take(), EncodeTimes::default());
    }

    fn average(total: Duration) -> Duration {
        total / LISTS
    }

    /// Prints where the time of 500 lists of four draws goes. Run with
    /// `cargo test -p worldrunner-render-post phase_split -- --ignored --nocapture`.
    #[test]
    #[ignore = "prints timings"]
    fn phase_split_of_500_lists_of_four_draws() {
        let (mut rig, queue) = rig();
        let authority = crate::test_authority(&queue);
        let operations = rig.chain(LISTS, DRAWS);
        encode_stats::take();
        let started = Instant::now();
        let packet = rig
            .registry
            .compile_operations(&rig.device, operations)
            .unwrap();
        let validate = started.elapsed();
        println!("admit counts: {:?}", encode_stats::take());
        for round in 1..=3 {
            let schedule = FrameEntries::ProgramThenFeatures {
                packet: &packet,
                registry: &rig.registry,
                passes: &[],
            };
            let started = Instant::now();
            let raster = crate::contracts::stock::compile_entries(
                &rig.device,
                crate::chain::Checks::Contract,
                &schedule.project(),
                &[],
                &[],
                &mut rig.registry.clone(),
                &worldrunner_render_gpu::census::MemoryCensus::new(),
            )
            .unwrap();
            let compile = started.elapsed();
            let counts = encode_stats::take();
            let mut encoder = authority.begin(&rig.device).unwrap();
            let started = Instant::now();
            raster.preflight_programs(schedule, &encoder).unwrap();
            let preflight = started.elapsed();
            let started = Instant::now();
            record_schedule(schedule, &raster, &mut encoder, &[], None, |_, _, _, _| {
                unreachable!("programs only")
            })
            .unwrap();
            let record = started.elapsed();
            encoder.finish().cancel();
            println!(
                "round {round}: validate {validate:?} ({:?}/list), compile_entries {compile:?} ({:?}/list), \
                 preflight {preflight:?} ({:?}/list), record {record:?} ({:?}/list)\n  \
                 compile counts {counts:?}\n  record counts {:?}",
                average(validate),
                average(compile),
                average(preflight),
                average(record),
                encode_stats::take(),
            );
        }
    }
}

/// A feature whose draws return `failure`, or nothing to report, and that counts its calls.
#[derive(Default)]
struct CountedDraw {
    failure: Option<FrameError>,
    draws: AtomicUsize,
    finishes: AtomicUsize,
}

impl PreparedFeature for CountedDraw {
    fn prepare(&mut self, _: &mut PrepareContext<'_>) -> Result<(), FrameError> {
        Ok(())
    }
    fn draw(&self, _: &DrawContext, _: &mut wgpu::RenderPass<'_>) -> DrawRecord {
        self.draws.fetch_add(1, Ordering::SeqCst);
        self.failure
            .clone()
            .map_or_else(DrawRecord::none, DrawRecord::failed)
    }
    fn finish_draws(&mut self, _: &mut PrepareContext<'_>, _: DrawRecords) {
        self.finishes.fetch_add(1, Ordering::SeqCst);
    }
}

/// `prepared` drawing in opaque entry `occurrence`.
fn drawing_in_opaque(occurrence: u32, prepared: &mut CountedDraw) -> BorrowedFeature<'_> {
    BorrowedFeature {
        declaration: crate::FeatureDeclaration {
            passes: vec![crate::FeaturePass::nth(PassSlot::Opaque, occurrence)],
            effects: Vec::new(),
        },
        prepared,
    }
}

#[test]
fn failed_second_feature_draw_returns_its_error_before_finish_draws() {
    let (device, queue) = noop();
    let (first, first_view) = feature(&device, "failure-first", 0);
    let (second, second_view) = feature(&device, "failure-second", 1);
    let passes = [first, second];
    let views = [first_view, second_view];
    let expected = FrameError::UnsupportedEffect("second raster draw failed");
    let mut successful = CountedDraw::default();
    let mut failing = CountedDraw {
        failure: Some(expected.clone()),
        ..CountedDraw::default()
    };
    let mut borrowed = [
        drawing_in_opaque(0, &mut successful),
        drawing_in_opaque(1, &mut failing),
    ];
    let mut chain = PostChain::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([4, 4], FORMAT, 1),
        Resources::default(),
        CopyOutput::new(&device, FORMAT),
        SceneDepth::Independent,
    )
    .unwrap();
    let authority = crate::test_authority(&queue);
    let mut encoder = authority.begin(&device).unwrap();
    let result = chain.encode_geometry(
        &device,
        &mut encoder,
        &FramePlan {
            entries: FrameEntries::Declared(&passes),
            views: &views,
            requested: &[],
        },
        &mut borrowed,
    );
    assert_eq!(result, Err(expected));
    assert_eq!(failing.draws.load(Ordering::SeqCst), 1);
    assert_eq!(failing.finishes.load(Ordering::SeqCst), 0);
    assert_eq!(successful.draws.load(Ordering::SeqCst), 1);
    assert_eq!(successful.finishes.load(Ordering::SeqCst), 0);
}

mod retained_cell_copy;
