use super::*;
use crate::{CaptureJitter, CaptureOutput, RetainedCaptureOutcome, RetainedEvent};
use worldrunner_render_gpu::{
    flight::FrameAdmission,
    submission::{SubmissionAuthority, Submitted, capture::CaptureWrites},
};
use worldrunner_render_scene::draw::SceneStatistics;

fn host() -> RetainedHost {
    RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap()
}

fn submit(device: &wgpu::Device, authority: &SubmissionAuthority) -> CompletionTicket {
    let lane = FrameAdmission::new(1).unwrap();
    let mut draw = None;
    let prepared = authority
        .prepare(device, |_, owner| {
            draw = Some(owner.clone());
            Ok::<_, ()>(())
        })
        .unwrap();
    let ticket = lane
        .submit_prepared(lane.try_acquire().unwrap(), prepared, None)
        .unwrap();
    ticket.wait(device).unwrap();
    assert_eq!(
        draw.unwrap().submission_serial(),
        Some(ticket.submitted().serial())
    );
    ticket
}

fn split(device: &wgpu::Device, authority: &SubmissionAuthority) -> (Submitted, u64) {
    let mut draw = None;
    let writes = CaptureWrites::new([], [], []).unwrap();
    let prefix = authority
        .begin_capture(device, writes, (), |_, owner, ()| {
            draw = Some(owner.clone());
            Ok::<_, ()>(())
        })
        .unwrap();
    let continuation = prefix.submit().unwrap();
    let scene = continuation.prefix_submission().clone();
    let mut lighting = None;
    let suffix = continuation
        .resume(
            device,
            |_, _| Ok::<_, ()>(()),
            |_, owner, (), ()| {
                lighting = Some(owner.clone());
                Ok(())
            },
        )
        .unwrap();
    let draw = draw.unwrap();
    let lighting = lighting.unwrap();
    assert!(draw.same_frame(&lighting));
    assert!(!draw.same_transaction(&lighting));
    suffix
        .submit()
        .unwrap()
        .finish(device, |_, _| Ok::<_, ()>(()))
        .unwrap();
    assert!(draw.capture_retired() && lighting.capture_retired());
    assert_eq!(draw.submission_serial(), Some(scene.serial()));
    let suffix = lighting.submission_serial().unwrap();
    assert_ne!(scene.serial(), suffix);
    (scene, suffix)
}

fn assert_capture_outcome(
    outcome: RetainedCaptureOutcome,
    cancel: bool,
    expected_scene: Option<u64>,
    serial: u64,
) {
    if cancel {
        assert_eq!(outcome, RetainedCaptureOutcome::Cancelled);
    } else {
        let RetainedCaptureOutcome::Completed {
            observation, frame, ..
        } = outcome
        else {
            panic!("mapped capture")
        };
        assert_eq!(observation.final_sample.frame, frame);
        assert_eq!(observation.final_sample.ordinal, 0);
        assert_eq!(observation.final_sample.renderer_generation, 8);
        assert_eq!(
            observation.final_sample.scene_submission,
            expected_scene.unwrap_or(serial)
        );
        assert_eq!(observation.final_sample.submission, serial);
    }
}

#[test]
fn delivered_image_keeps_its_ticket_across_later_submission_or_cancellation() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    for (fitted, cancel) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut host = host();
        let id = host.request_capture(0).unwrap();
        let mut captures = super::super::Captures::default();
        let mut mapped = Products::mapped_pixel(9);
        let prefix = fitted.then(|| split(&device, &authority).0);
        let expected_scene = prefix.as_ref().map(Submitted::serial);
        mapped.bind_scene(8, prefix);
        let image = submit(&device, &authority);
        let serial = image.submitted().serial();
        captures
            .submitted(
                &mut host.render,
                Some((id, mapped)),
                image,
                &CaptureCompletion {
                    frame: 0,
                    time: Duration::ZERO,
                    scene: SceneStatistics::default(),
                    temporal_history_reset: crate::TemporalHistoryReset::None,
                },
                None,
            )
            .unwrap();
        if cancel {
            host.render.captures.cancel();
        }
        let later = submit(&device, &authority);
        assert_ne!(serial, later.submitted().serial());
        host.stage_render();
        captures.collect(&mut host.render).unwrap();
        host.apply_render_effects();
        let Some(RetainedEvent::Capture { outcome, .. }) = host.take_capture_event() else {
            panic!("capture")
        };
        assert_capture_outcome(outcome, cancel, expected_scene, serial);
        assert!(host.take_capture_event().is_none());
    }
}

fn active_capture(host: &RetainedHost, id: u64, recipe: RetainedCaptureRecipe) -> Active {
    let size = Viewport {
        width: 1,
        height: 1,
    };
    Active {
        id,
        frame: 7,
        scene: Some(SceneStatistics::default()),
        time: Duration::ZERO,
        temporal_history_reset: crate::TemporalHistoryReset::CameraCut,
        view: host.view().unwrap().unwrap(),
        size,
        sample: 0,
        accumulation: Accumulation::new(size, &recipe),
        recipe,
        record: None,
        pending: None,
    }
}

fn assert_accumulated_capture(host: &mut RetainedHost, scene: u64, suffix: u64, serial: u64) {
    let Some(RetainedEvent::Capture {
        outcome:
            RetainedCaptureOutcome::RecipeCompleted {
                frame,
                products,
                observation,
                ..
            },
        ..
    }) = host.take_capture_event()
    else {
        panic!("completed recipe")
    };
    assert_eq!(frame, 7);
    assert_eq!(
        observation.temporal_history_reset,
        crate::TemporalHistoryReset::CameraCut
    );
    assert_eq!(products.srgb8.unwrap().pixels, [5; 4]);
    assert_eq!(observation.final_sample.frame, 9);
    assert_eq!(observation.final_sample.ordinal, 1);
    assert_eq!(observation.final_sample.renderer_generation, 8);
    assert_eq!(observation.final_sample.scene_submission, scene);
    assert_ne!(observation.final_sample.scene_submission, suffix);
    assert_eq!(observation.final_sample.submission, serial);
}

#[test]
fn accumulated_image_keeps_first_statistics_and_last_contributing_ticket() {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    let mut host = host();
    let recipe = RetainedCaptureRecipe::new(
        1,
        2,
        CaptureJitter::None,
        false,
        vec![CaptureOutput::Srgb8],
        u64::MAX,
    )
    .unwrap();
    let id = host.request_capture_recipe(0, recipe.clone()).unwrap();
    let mut active = active_capture(&host, id, recipe);
    let mut first = Products::mapped_pixel(2);
    first.bind_scene(3, None);
    active.pending = Some((first, submit(&device, &authority), 7));
    host.stage_render();
    assert!(active.collect(&mut host.render).unwrap().is_none());
    host.apply_render_effects();
    assert!(host.take_capture_event().is_none());
    let warmup = submit(&device, &authority);
    let (prefix, suffix) = split(&device, &authority);
    let scene = prefix.serial();
    let mut mapped = Products::mapped_pixel(8);
    mapped.bind_scene(8, Some(prefix));
    let unrelated = submit(&device, &authority);
    let last = submit(&device, &authority);
    let serial = last.submitted().serial();
    assert_ne!(serial, warmup.submitted().serial());
    assert_ne!(scene, unrelated.submitted().serial());
    assert_ne!(scene, serial);
    active.pending = Some((mapped, last, 9));
    let later = submit(&device, &authority);
    assert_ne!(serial, later.submitted().serial());
    host.stage_render();
    let sample = active.collect(&mut host.render).unwrap().unwrap();
    host.apply_render_effects();
    host.stage_render();
    active.finish(&mut host.render, sample).unwrap();
    host.apply_render_effects();
    assert_accumulated_capture(&mut host, scene, suffix, serial);
}
