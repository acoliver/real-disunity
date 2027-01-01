use super::*;
use crate::*;

#[test]
fn raw_counter_pairs_reject_unusable_values_but_allow_resolution_limited_intervals() {
    assert_eq!(ticks_to_ns(0, 0, 2.0), None);
    assert_eq!(ticks_to_ns(13, 10, 2.0), None);
    assert_eq!(ticks_to_ns(10, 10, 2.0), Some(0.0));
    assert_eq!(ticks_to_ns(10, 13, 2.0), Some(6.0));
}

fn pairs(ticks: &[(u64, u64)]) -> Vec<(PassId, u64, u64)> {
    (0..)
        .zip(ticks)
        .map(|(level, &(begin, end))| (PassId::Stage(StageId::new("stage", level)), begin, end))
        .collect()
}

fn exclusive(ticks: &[(u64, u64)], period: f64) -> Vec<Option<f64>> {
    pass_timings(&pairs(ticks), period)
        .iter()
        .map(|pass| pass.exclusive_ns)
        .collect()
}

#[test]
fn sequential_passes_have_exclusive_time_equal_to_their_span() {
    let timings = pass_timings(&pairs(&[(10, 14), (14, 20), (25, 26)]), 2.0);
    assert_eq!(
        timings.iter().map(|p| p.duration_ns).collect::<Vec<_>>(),
        [Some(8.0), Some(12.0), Some(2.0)]
    );
    assert!(timings.iter().all(|p| p.exclusive_ns == p.duration_ns));
}

#[test]
fn passes_that_begin_early_and_end_in_order_split_the_covered_time_between_them() {
    // The tile-renderer pattern: every vertex stage starts at once and fragments finish in turn.
    let ticks = [(100, 130), (101, 150), (102, 151), (103, 200)];
    let timings = pass_timings(&pairs(&ticks), 1.0);
    assert_eq!(
        timings.iter().map(|p| p.duration_ns).collect::<Vec<_>>(),
        [Some(30.0), Some(49.0), Some(49.0), Some(97.0)]
    );
    assert_eq!(
        timings.iter().map(|p| p.exclusive_ns).collect::<Vec<_>>(),
        [Some(30.0), Some(20.0), Some(1.0), Some(49.0)]
    );
    let frame = FrameTiming {
        frame_id: 1,
        passes: timings,
    };
    assert_eq!(frame.exclusive_total_ns().to_bits(), 100.0_f64.to_bits());
}

#[test]
fn a_pass_nested_inside_an_earlier_one_adds_no_exclusive_time() {
    assert_eq!(
        exclusive(&[(10, 100), (20, 50), (60, 100)], 1.0),
        [Some(90.0), Some(0.0), Some(0.0)]
    );
}

#[test]
fn a_gap_between_passes_is_not_attributed_to_either() {
    let ticks = [(10, 20), (50, 60)];
    assert_eq!(exclusive(&ticks, 1.0), [Some(10.0), Some(10.0)]);
    let frame = FrameTiming {
        frame_id: 1,
        passes: pass_timings(&pairs(&ticks), 1.0),
    };
    assert_eq!(frame.exclusive_total_ns().to_bits(), 20.0_f64.to_bits());
}

#[test]
fn an_invalid_pair_has_no_exclusive_time_and_does_not_move_the_covered_end() {
    // The all-zero and reversed pairs would, if counted, raise the covered end past the last pass.
    let timings = pass_timings(&pairs(&[(10, 20), (0, 0), (500, 40), (15, 30)]), 1.0);
    assert_eq!(
        timings.iter().map(|p| p.duration_ns).collect::<Vec<_>>(),
        [Some(10.0), None, None, Some(15.0)]
    );
    assert_eq!(
        timings.iter().map(|p| p.exclusive_ns).collect::<Vec<_>>(),
        [Some(10.0), None, None, Some(10.0)]
    );
    let frame = FrameTiming {
        frame_id: 1,
        passes: timings,
    };
    assert_eq!(frame.exclusive_total_ns().to_bits(), 20.0_f64.to_bits());
}

#[test]
fn a_resolution_limited_pair_inside_covered_time_is_zero_and_zero_period_gives_zero() {
    assert_eq!(
        exclusive(&[(10, 30), (15, 15)], 1.0),
        [Some(20.0), Some(0.0)]
    );
    assert_eq!(
        exclusive(&[(10, 30), (20, 40)], 0.0),
        [Some(0.0), Some(0.0)]
    );
    assert_eq!(
        pass_timings(&pairs(&[(10, 30)]), 0.0)[0].duration_ns,
        Some(0.0)
    );
}

#[test]
fn exclusive_time_is_converted_once_from_exact_ticks() {
    let past_f32_precision = 1_u64 << 40;
    assert_eq!(
        exclusive(
            &[
                (past_f32_precision, past_f32_precision + 3),
                (past_f32_precision + 1, past_f32_precision + 7)
            ],
            1.0
        ),
        [Some(3.0), Some(4.0)]
    );
}

#[test]
fn a_refused_frame_releases_its_timing_slot_and_reports_no_timing() {
    let (device, queue) = device(wgpu::Features::TIMESTAMP_QUERY);
    let authority = crate::test_authority(&queue);
    let mut timer = PassTimer::new(&device, &authority, TimingMode::Optional).unwrap();
    if timer.support() == TimingSupport::Unsupported {
        return;
    }
    let refused = authority.prepare(&device, |_, _| {
        timer.begin_frame(1);
        assert!(timer.stamp(PassId::Resolve).is_some());
        Err::<(), _>("refused")
    });
    assert!(refused.is_err());
    drop(refused);
    let slot = timer.active;
    assert!(
        slot.is_some(),
        "the refused frame never finished its timing"
    );

    let retried = authority
        .prepare(&device, |encoder, _| {
            timer.begin_frame(2);
            assert_eq!(timer.active, slot);
            timer.finish_frame(encoder);
            Ok::<_, ()>(())
        })
        .unwrap();
    retried.cancel();
    assert!(timer.take_ready().unwrap().is_empty());
    assert_eq!(timer.dropped_frames(), 0);
}

#[test]
fn gpu_overfull_pass_lists_drop_whole_samples_and_release_timing_admission() {
    let (device, queue) = device(wgpu::Features::TIMESTAMP_QUERY);
    let mut timer = PassTimer::new(
        &device,
        &crate::test_authority(&queue),
        TimingMode::Optional,
    )
    .unwrap();
    if timer.support() == TimingSupport::Unsupported {
        return;
    }
    timer.begin_frame(7);
    for _ in 0..MAX_PASSES {
        assert!(
            timer
                .stamp(PassId::Geometry(PassEntry::new(PassSlot::Opaque)))
                .is_some()
        );
    }
    assert!(timer.stamp(PassId::Resolve).is_none());
    let mut encoder = worldrunner_render_gpu::submission::SubmissionAuthority::new(queue.clone())
        .begin(&device)
        .unwrap();
    timer.finish_frame(&mut encoder);
    assert_eq!(timer.dropped_frames(), 1);
    assert!(timer.take_ready().unwrap().is_empty());
    timer.begin_frame(8);
    assert!(timer.active.is_some());
    timer.finish_frame(&mut encoder);
    encoder.finish().submit().unwrap().index().unwrap();
    device.poll(wgpu::PollType::Poll).unwrap();
}

/// The sampled frame's own submission carries no resolve. The timestamps are resolved, copied and
/// mapped by one later submission of the same authority, made only after the sampled submission
/// completed: Metal resolves incomplete samples when the resolve shares the sampled submission
/// (issue 9f99236ea41c). The submission serials are what this test observes, so it runs the same
/// on every adapter with timestamps; the Metal sample rate is checked on Metal itself.
#[test]
fn gpu_timestamps_resolve_in_a_later_submission_after_the_sampled_one_completes() {
    let (device, queue) = device(wgpu::Features::TIMESTAMP_QUERY);
    let mut timer = PassTimer::new(
        &device,
        &crate::test_authority(&queue),
        TimingMode::Optional,
    )
    .unwrap();
    if timer.support() == TimingSupport::Unsupported {
        eprintln!("timestamp capability branch: Unsupported");
        return;
    }
    let authority = worldrunner_render_gpu::submission::SubmissionAuthority::new(queue.clone());
    let mut encoder = authority.begin(&device).unwrap();
    timer.begin_frame(5);
    let stamp = timer.stamp(PassId::Resolve).unwrap();
    drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("sampled pass"),
        timestamp_writes: Some(stamp.compute()),
    }));
    timer.finish_frame(&mut encoder);
    encoder.finish().submit().unwrap().index().unwrap();
    assert_sampled_submission_is_pending(&authority, &mut timer);

    // `take_ready` only pushes the resolve to the authority's lane; an unindexed poll waits only
    // for work the lane has already put on the queue.
    let wait = || {
        authority.wait_submitted().unwrap();
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .unwrap();
    };
    wait();
    assert_eq!(
        authority.completed_serial(),
        1,
        "the sampled frame completed"
    );
    let mut frames = Vec::new();
    for _ in 0..4 {
        frames.extend(timer.take_ready().unwrap());
        wait();
    }
    assert_eq!(
        authority.submitted_serial(),
        2,
        "the resolve is one later submission of the sampled frame's authority"
    );
    assert_eq!(frames.len(), 1, "the sampled frame's timing is read back");
    assert_eq!(frames[0].frame_id, 5);
    assert_eq!(frames[0].passes.len(), 1);
    assert_eq!(frames[0].passes[0].pass_id, PassId::Resolve);
}

fn assert_sampled_submission_is_pending(
    authority: &worldrunner_render_gpu::submission::SubmissionAuthority,
    timer: &mut PassTimer,
) {
    assert_eq!(
        authority.submitted_serial(),
        1,
        "the sampled frame is one submission"
    );
    // The authority learns of completion only while the host polls the device, so before any
    // poll the sampled frame has not completed as far as the timer can tell.
    assert_eq!(authority.completed_serial(), 0);
    assert!(timer.take_ready().unwrap().is_empty());
    assert_eq!(
        authority.submitted_serial(),
        1,
        "nothing is resolved before the sampled submission completes"
    );
}

fn sampled_target(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sampled target"),
        size: wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

/// A frame recorded outside a transaction has no authority to wait on, so its resolve waits for
/// that frame's own submission. A take between `finish_frame` and the frame's submission must not
/// resolve on the strength of earlier work: the timestamps would be read before they are written.
#[test]
fn gpu_an_untransacted_frame_resolves_after_its_own_submission_not_earlier_work() {
    let (device, queue) = device(wgpu::Features::TIMESTAMP_QUERY);
    let mut timer = PassTimer::new(
        &device,
        &crate::test_authority(&queue),
        TimingMode::Optional,
    )
    .unwrap();
    if timer.support() == TimingSupport::Unsupported {
        eprintln!("timestamp capability branch: Unsupported");
        return;
    }
    let wait = || {
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .unwrap();
    };
    // The sampled pass clears a target: an empty stamped compute pass yields no usable
    // timestamps on Metal whenever it is resolved (board 67 post 1840).
    let target = sampled_target(&device);
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    timer.begin_frame(6);
    let stamp = timer.stamp(PassId::Resolve).unwrap();
    drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("sampled pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::GREEN),
                store: wgpu::StoreOp::Store,
            },
        })],
        timestamp_writes: Some(stamp.render()),
        ..wgpu::RenderPassDescriptor::default()
    }));
    timer.finish_frame(&mut encoder);
    for _ in 0..3 {
        assert!(timer.take_ready().unwrap().is_empty());
        wait();
    }
    queue.submit([encoder.finish()]);
    let frames = crate::timing_test_support::take_frames(&device, 1, || timer.take_ready());
    assert_eq!(frames[0].frame_id, 6);
    assert!(
        frames[0].passes[0].duration_ns.is_some(),
        "the resolve read the timestamps after the frame wrote them"
    );
}

/// A resolve the authority refuses for good (here a lost device) is reported, and the slot is
/// released, so later frames are still timed instead of the ring filling with frames that can
/// never be resolved.
#[test]
fn gpu_a_resolve_refused_for_good_is_reported_and_releases_its_slot() {
    let (device, queue) = device(wgpu::Features::TIMESTAMP_QUERY);
    let mut timer = PassTimer::new(
        &device,
        &crate::test_authority(&queue),
        TimingMode::Optional,
    )
    .unwrap();
    if timer.support() == TimingSupport::Unsupported {
        eprintln!("timestamp capability branch: Unsupported");
        return;
    }
    let authority = worldrunner_render_gpu::submission::SubmissionAuthority::new(queue.clone());
    let mut encoder = authority.begin(&device).unwrap();
    timer.begin_frame(7);
    let stamp = timer.stamp(PassId::Resolve).unwrap();
    drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: Some("sampled pass"),
        timestamp_writes: Some(stamp.compute()),
    }));
    timer.finish_frame(&mut encoder);
    encoder.finish().submit().unwrap().index().unwrap();
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
    authority.report_device_loss("test".into());
    assert!(
        timer.take_ready().is_err(),
        "a resolve the authority refuses for good is an error, not a retry"
    );
    for frame in 8..8 + TIMING_RING_SIZE as u64 {
        timer.begin_frame(frame);
        assert!(timer.active.is_some(), "frame {frame} gets a slot");
        timer.active = None;
    }
}

/// A GPU-bound host with the most frames in flight the admission allows times every frame. Such a
/// host takes timings at the start of each frame, as the viewer does, and learns that a frame
/// completed only when its admission waits for the oldest frame in flight. Here the "GPU" is a
/// queue of finished encoders: the oldest reaches the device (a no-op device, so this runs without
/// a GPU) only when the admission waits for it. A sampled frame then holds its slot from its own
/// begin until the frame `in_flight + 2` later begins. With a ring of three, two of every five
/// frames were declined (the lake flight with three frames in flight carried timings on 3 of 5
/// rows).
#[test]
fn a_gpu_bound_host_with_the_most_frames_in_flight_times_every_frame() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::TIMESTAMP_QUERY,
        ..wgpu::DeviceDescriptor::default()
    });
    let authority = crate::test_authority(&queue);
    let mut timer = PassTimer::new(&device, &authority, TimingMode::Required).unwrap();
    let in_flight = worldrunner_render_gpu::flight::MAX_FRAMES_IN_FLIGHT;
    let mut on_gpu = std::collections::VecDeque::new();
    let mut timed_frames = Vec::new();
    let frame_count = 40;
    for frame in 0..frame_count {
        timed_frames.extend(timer.take_ready().unwrap().iter().map(|t| t.frame_id));
        if on_gpu.len() == in_flight {
            queue.submit([on_gpu.pop_front().unwrap()]);
            authority.wait_submitted().unwrap();
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        timer.begin_frame(frame);
        let stamp = timer.stamp(PassId::Resolve);
        drop(encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("sampled pass"),
            timestamp_writes: stamp.as_ref().map(Stamp::compute),
        }));
        timer.finish_frame(&mut encoder);
        on_gpu.push_back(encoder.finish());
    }
    assert_eq!(
        timer.dropped_frames(),
        0,
        "frames declined by a full ring; timed: {timed_frames:?}"
    );
    let settled = frame_count - u64::try_from(in_flight).unwrap() - 2;
    assert_eq!(timed_frames, (0..settled).collect::<Vec<_>>());
}

fn device(features: wgpu::Features) -> (wgpu::Device, wgpu::Queue) {
    crate::gpu_tests::gpu_with_optional_features(features)
}
#[test]
fn unavailable_optional_is_unsupported_and_required_fails() {
    let (device, queue) = device(wgpu::Features::empty());
    assert_eq!(
        PassTimer::new(
            &device,
            &crate::test_authority(&queue),
            TimingMode::Optional
        )
        .unwrap()
        .support(),
        TimingSupport::Unsupported
    );
    assert!(matches!(
        PassTimer::new(
            &device,
            &crate::test_authority(&queue),
            TimingMode::Required
        ),
        Err(TimingError::Unsupported)
    ));
    assert_eq!(
        PassTimer::new(
            &device,
            &crate::test_authority(&queue),
            TimingMode::Disabled
        )
        .unwrap()
        .support(),
        TimingSupport::Disabled
    );
    assert_eq!(ticks_to_ns(100, 125, 2.5), Some(62.5));
    assert_eq!(ticks_to_ns(u64::MAX - 1, 1, 2.0), None);
    assert_eq!(ticks_to_ns((1_u64 << 36) - 2, 1, 2.0), None);
    assert_eq!(ticks_to_ns(1_u64 << 60, (1_u64 << 60) + 3, 2.0), Some(6.0));
}

struct Factory;
impl StageFactory for Factory {
    fn build(
        &self,
        device: &wgpu::Device,
        census: &worldrunner_render_gpu::census::MemoryCensus,
        targets: &FrameTargets,
        resources: &Resources,
    ) -> Result<StageSet, PostError> {
        let mut set = CopyOutput::new(device, targets.config().format)
            .build(device, census, targets, resources)?;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl("@compute @workgroup_size(1) fn main() {}".into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        set.stages.insert(
            0,
            Stage {
                id: crate::StageId::new("compute probe", 0),
                label: "compute probe".into(),
                enabled: true,
                operation: Operation::Compute {
                    pipeline,
                    groups: vec![],
                    dispatch: [1; 3],
                },
            },
        );
        Ok(set)
    }
}

#[test]
fn gpu_timing_covers_executor_order_and_unread_ring_never_blocks_rendering() {
    let (device, queue) = device(wgpu::Features::TIMESTAMP_QUERY);
    let mut chain = PostChain::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba8Unorm, 4),
        Resources::default(),
        Factory,
        crate::SceneDepth::Independent,
    )
    .unwrap();
    let support = chain
        .configure_timing(
            &device,
            &crate::test_authority(&queue),
            TimingMode::Optional,
        )
        .unwrap();
    eprintln!("timestamp capability branch: {support:?}");
    let available = device.features().contains(wgpu::Features::TIMESTAMP_QUERY);
    assert_eq!(
        support,
        if available {
            TimingSupport::Supported
        } else {
            TimingSupport::Unsupported
        }
    );
    let (passes, views) = fixture(&device, &chain);
    let output = color_texture(
        &device,
        "timed output",
        [8, 8],
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let output_view = output.create_view(&wgpu::TextureViewDescriptor::default());
    render_frames(&device, &queue, &mut chain, &passes, &views, &output_view);
    let expected = if available { TIMING_RING_SIZE } else { 0 };
    let frames =
        crate::timing_test_support::take_frames(&device, expected, || chain.take_timings());
    assert_results(&device, &queue, &chain, &passes, &output_view, frames);
    let bytes = Readback::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([8, 8], wgpu::TextureFormat::Rgba8Unorm, 1),
        4096,
    )
    .unwrap()
    .read(&device, &crate::test_authority(&queue), &output)
    .unwrap();
    assert!(bytes.chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 255]));
}

fn opaque_pass(
    occurrence: u32,
    resource: ResourceRef,
    format: wgpu::TextureFormat,
) -> PassDeclaration {
    let mut pass = PassDeclaration::nth(PassSlot::Opaque, occurrence);
    pass.color = Some(AttachmentDeclaration {
        resource,
        format,
        size: [8, 8],
        samples: 1,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    pass
}

#[test]
fn gpu_timing_names_a_repeated_role_by_occurrence_and_keeps_the_first_name() {
    let (device, queue) = device(wgpu::Features::TIMESTAMP_QUERY);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut chain = PostChain::new(
        &device,
        &worldrunner_render_gpu::census::MemoryCensus::new(),
        FrameConfig::new([8, 8], format, 1),
        Resources::default(),
        Factory,
        crate::SceneDepth::Independent,
    )
    .unwrap();
    let support = chain
        .configure_timing(
            &device,
            &crate::test_authority(&queue),
            TimingMode::Optional,
        )
        .unwrap();
    eprintln!("timestamp capability branch: {support:?}");
    let available = device.features().contains(wgpu::Features::TIMESTAMP_QUERY);
    let mut passes = Vec::new();
    let mut views = Vec::new();
    let mut textures = Vec::new();
    for occurrence in 0..2 {
        let resource = ResourceRef::new(["first opaque", "second opaque"][occurrence as usize]);
        let texture = color_texture(&device, resource.name, [8, 8], format);
        views.push(AttachmentView::new(resource, &texture).unwrap());
        textures.push(texture);
        passes.push(opaque_pass(occurrence, resource, format));
    }
    let output = color_texture(&device, "repeated output", [8, 8], format);
    let output_view = output.create_view(&wgpu::TextureViewDescriptor::default());
    render_frames(&device, &queue, &mut chain, &passes, &views, &output_view);
    let expected = if available { TIMING_RING_SIZE } else { 0 };
    let frames =
        crate::timing_test_support::take_frames(&device, expected, || chain.take_timings());
    assert_eq!(frames.len(), expected);
    for frame in &frames {
        let ids: Vec<_> = frame
            .passes
            .iter()
            .take(2)
            .map(|pass| pass.pass_id)
            .collect();
        assert_eq!(
            ids,
            [
                PassId::Geometry(PassEntry::new(PassSlot::Opaque)),
                PassId::Geometry(PassEntry::nth(PassSlot::Opaque, 1)),
            ]
        );
        let names: Vec<_> = ids.iter().map(PassId::to_string).collect();
        assert_eq!(names, ["Geometry(Opaque)", "Geometry(Opaque#1)"]);
    }
}

fn shadow_texture(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 8,
            height: 8,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

fn fixture(
    device: &wgpu::Device,
    chain: &PostChain<Factory>,
) -> (Vec<PassDeclaration>, Vec<AttachmentView>) {
    let color = ResourceRef::new("color");
    let depth = ResourceRef::new("depth");
    let mut views = vec![
        AttachmentView::new(color, chain.targets().scene().texture()).unwrap(),
        AttachmentView::new(depth, chain.targets().depth().texture()).unwrap(),
    ];
    let mut passes = Vec::new();
    for cascade in 0..4 {
        let resource = ResourceRef {
            layer: 0,
            version: cascade,
            ..ResourceRef::new("shadow")
        };
        let texture = shadow_texture(device);
        views.push(AttachmentView::new(resource, &texture).unwrap());
        let mut pass = PassDeclaration::new(PassSlot::ShadowCasters(cascade));
        pass.depth = Some(AttachmentDeclaration {
            resource,
            format: wgpu::TextureFormat::Depth32Float,
            size: [8, 8],
            samples: 1,
            load: AttachmentLoad::ClearDepth(1.0),
            store: wgpu::StoreOp::Store,
            read_only: false,
        });
        passes.push(pass);
    }
    let mut opaque = PassDeclaration::new(PassSlot::Opaque);
    opaque.color = Some(AttachmentDeclaration {
        resource: color,
        format: wgpu::TextureFormat::Rgba8Unorm,
        size: [8, 8],
        samples: 4,
        load: AttachmentLoad::ClearColor(wgpu::Color::BLACK),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    opaque.depth = Some(AttachmentDeclaration {
        resource: depth,
        format: wgpu::TextureFormat::Depth32Float,
        size: [8, 8],
        samples: 4,
        load: AttachmentLoad::ClearDepth(1.0),
        store: wgpu::StoreOp::Store,
        read_only: false,
    });
    passes.push(opaque);
    (passes, views)
}

fn render_frames(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    chain: &mut PostChain<Factory>,
    passes: &[PassDeclaration],
    views: &[AttachmentView],
    output_view: &wgpu::TextureView,
) {
    let mut submission = None;
    // Five frames more than the ring holds: the unread ring declines them and rendering goes on.
    for frame_id in 10..10 + TIMING_RING_SIZE as u64 + 5 {
        let mut encoder =
            worldrunner_render_gpu::submission::SubmissionAuthority::new(queue.clone())
                .begin(device)
                .unwrap();
        chain.begin_timing(frame_id).unwrap();
        chain
            .encode_geometry(
                device,
                &mut encoder,
                &FramePlan {
                    entries: crate::FrameEntries::Declared(passes),
                    views,
                    requested: &[],
                },
                &mut [],
            )
            .unwrap();
        chain.encode_resolve(&mut encoder);
        chain.encode(&mut encoder, output_view);
        chain.finish_timing(&mut encoder).unwrap();
        submission = Some(encoder.finish().submit().unwrap());
        device.poll(wgpu::PollType::Poll).unwrap();
    }
    device
        .poll(wgpu::PollType::Wait {
            submission_index: submission.map(|submitted| submitted.index().unwrap()),
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
}

fn assert_results(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    chain: &PostChain<Factory>,
    passes: &[PassDeclaration],
    output_view: &wgpu::TextureView,
    frames: Vec<FrameTiming>,
) {
    if device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
        assert_eq!(chain.dropped_timing_frames(), 5);
        assert_eq!(
            frames.iter().map(|f| f.frame_id).collect::<Vec<_>>(),
            (10..10 + TIMING_RING_SIZE as u64).collect::<Vec<_>>()
        );
        let expected: Vec<_> = passes
            .iter()
            .map(|pass| PassId::Geometry(pass.entry()))
            .chain([
                PassId::Resolve,
                PassId::Stage(StageId::new("compute probe", 0)),
                PassId::Stage(StageId::new("post copy output", 0)),
            ])
            .collect();
        let unavailable = frames
            .iter()
            .flat_map(|frame| &frame.passes)
            .filter(|pass| pass.duration_ns.is_none())
            .count();
        assert_eq!(
            chain.unavailable_timing_passes(),
            u64::try_from(unavailable).unwrap()
        );
        for frame in frames {
            assert_eq!(
                frame.passes.iter().map(|p| p.pass_id).collect::<Vec<_>>(),
                expected
            );
            assert!(
                frame
                    .passes
                    .iter()
                    .filter_map(|p| p.duration_ns)
                    .all(|duration| duration.is_finite() && duration >= 0.0)
            );
        }
        assert!(chain.take_timings().unwrap().is_empty());
        let mut encoder =
            worldrunner_render_gpu::submission::SubmissionAuthority::new(queue.clone())
                .begin(device)
                .unwrap();
        chain.begin_timing(99).unwrap();
        chain.encode(&mut encoder, output_view);
        chain.finish_timing(&mut encoder).unwrap();
        let submitted = encoder.finish().submit().unwrap();
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submitted.index().unwrap()),
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .unwrap();
        let next = crate::timing_test_support::take_frames(device, 1, || chain.take_timings());
        assert_eq!(next[0].frame_id, 99);
    } else {
        assert!(frames.is_empty());
    }
}

#[test]
fn gpu_synthetic_counter_wraps_are_unavailable_counted_and_release_slots() {
    let (device, queue) = device(wgpu::Features::TIMESTAMP_QUERY);
    let mut timer = PassTimer::new(
        &device,
        &crate::test_authority(&queue),
        TimingMode::Optional,
    )
    .unwrap();
    eprintln!("wrap timing capability branch: {:?}", timer.support());
    if timer.support() == TimingSupport::Unsupported {
        return;
    }
    for (frame, begin, end) in [
        (1, 0, 0),
        (2, (1_u64 << 36) - 2, 1),
        (3, u64::MAX - 1, 1),
        (4, 10, 13),
        (5, 20, 23),
    ] {
        timer.begin_frame(frame);
        timer.stamp(PassId::Resolve).unwrap();
        assert_eq!(timer.active, Some(0), "completed slots must be reused");
        let slot = &mut timer.slots[timer.active.take().unwrap()];
        let bytes: Vec<_> = [begin, end]
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .collect();
        queue.write_buffer(&slot.readback, 0, &bytes);
        let submitted = queue.submit([]);
        let (send, receive) = mpsc::sync_channel(1);
        slot.readback
            .slice(..16)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        slot.pending = Some(receive);
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submitted),
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .unwrap();
        let ready = timer.take_ready().unwrap();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].frame_id, frame);
        assert_eq!(ready[0].passes[0].pass_id, PassId::Resolve);
        if frame < 4 {
            assert_eq!(ready[0].passes[0].duration_ns, None);
            assert_eq!(timer.unavailable_passes(), frame);
        } else {
            assert_eq!(ready[0].passes[0].duration_ns, Some(3.0 * timer.period_ns));
            assert_eq!(timer.unavailable_passes(), 3);
        }
        assert_eq!(timer.dropped_frames(), 0);
        assert!(timer.slots.iter().all(|slot| slot.pending.is_none()));
    }
}
