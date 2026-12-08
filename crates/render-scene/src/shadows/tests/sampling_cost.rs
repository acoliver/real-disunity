//! Deterministic sampling-cost regression plus informational ordinary-scene GPU times.
use super::*;
use crate::device::DeviceRequest;
use crate::offscreen::OffscreenTarget;
use worldrunner_render_post::{FrameTiming, PassId, TimingMode, TimingSupport};

#[test]
fn ordinary_material_gpu_sampling_cost() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let base = context();
    let context = pollster::block_on(GpuContext::from_adapter(
        base.adapter().clone(),
        &DeviceRequest {
            features: wgpu::Features::empty(),
            timing: TimingMode::Optional,
            ..DeviceRequest::default()
        },
    ))
    .unwrap();
    let casters: Vec<_> = (0..1_024)
        .map(|i| [(i % 32) * 150 - 2_325, (i / 32) * 150 - 2_325, 1_000])
        .collect();
    for alpha in [None, Some([255, 0, 255, 0])] {
        let source = scene(&casters, 600_000, alpha);
        report_sampling_time(&context, &source);
    }
    crate::shader::impostor_cost_tests::assert_ordinary_material_cost();
}

fn report_sampling_time(context: &GpuContext, source: &RenderScene) {
    let mut renderer = shadowed(context, source, settings()).unwrap();
    let mut scheduler = crate::compositor::FrameRenderer::new(context.device());
    let support = scheduler
        .configure_timing(context.device(), context.submission(), TimingMode::Optional)
        .unwrap();
    if support != TimingSupport::Supported {
        println!("ordinary material GPU timestamps unavailable");
        return;
    }
    let view = view();
    let target = OffscreenTarget::new(context.device(), view.viewport()).unwrap();
    let mut opaque_ns = Vec::new();
    for frame in 0..40 {
        let timing = timed_frame(
            &mut renderer,
            &mut scheduler,
            context,
            &view,
            &target,
            frame,
        );
        if frame >= 8 {
            opaque_ns.extend(timing.passes.iter().filter_map(|pass| {
                (pass.pass_id == PassId::Geometry(PassEntry::new(PassSlot::Opaque)))
                    .then_some(pass.duration_ns)
                    .flatten()
            }));
        }
    }
    let alpha = source.resources().materials()[1].alpha_mode();
    if opaque_ns.is_empty() {
        println!("ordinary {alpha:?} GPU timestamps unavailable (no valid opaque pairs)");
    } else {
        opaque_ns.sort_by(f64::total_cmp);
        println!(
            "ordinary {alpha:?}: opaque GPU median {:.3} ms, {} valid samples; 1024 casters, 257x241",
            opaque_ns[opaque_ns.len() / 2] / 1_000_000.0,
            opaque_ns.len()
        );
    }
}

fn timed_frame(
    renderer: &mut ShadowedScene,
    scheduler: &mut crate::compositor::FrameRenderer,
    context: &GpuContext,
    view: &SceneView,
    target: &OffscreenTarget,
    frame: u64,
) -> FrameTiming {
    let mut encoder = context.submission().begin(context.device()).unwrap();
    scheduler.begin_timing(frame).unwrap();
    renderer
        .encode_with(
            context,
            view,
            ColorDepth {
                color: &target.color_attachment(),
                depth: &target.depth_attachment(),
            },
            &mut encoder,
            scheduler,
        )
        .unwrap();
    scheduler.finish_timing(&mut encoder).unwrap();
    let submission = encoder.finish().submit().unwrap();
    context
        .device()
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission.index().unwrap()),
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .unwrap();
    let mut timings =
        crate::test_support::take_timings(context.device(), 1, || scheduler.take_timings());
    let timing = timings.pop().expect("required frame timestamp result");
    assert_eq!(timing.frame_id, frame);
    timing
}
