//! What the persistent targets of a game report while a frame is in preparation. A fitted capture
//! submits the frame in two segments, and the first one records what it wrote before the second
//! one plans, so the second must still see the targets as the frame found them.
use super::test_rig::{KEPT, Rig};
use super::{ColorOutput, GamePassSpec, GameTargets, TargetDeclaration, TargetExtent};
use worldrunner_render_gpu::submission::capture::CaptureWrites;
use worldrunner_render_post::{
    FrameError, FrameState, GameFeatureId, GamePassId, PassDeclaration, PassSlot, PlanningViews,
};

const FEATURE: GameFeatureId = GameFeatureId::new("frame start");
const WRITER: GamePassId = GamePassId {
    feature: FEATURE,
    pass: "retained target",
    index: 0,
};

/// The pass of a game that writes layer 0, as a feature plans it into the frame's list.
fn writer(targets: &GameTargets) -> PassDeclaration {
    let target = TargetDeclaration::new(
        KEPT,
        wgpu::TextureFormat::Rgba8Unorm,
        TargetExtent::Fixed([4, 4]),
    );
    let mut passes = vec![PassDeclaration::new(PassSlot::Opaque)];
    let spec = GamePassSpec::new(WRITER)
        .at(FrameState::UnderOpaque)
        .writing([ColorOutput::Target(target.layer(0))]);
    targets
        .plan_pass(&spec, &mut passes, &mut PlanningViews::new(&mut Vec::new()))
        .unwrap();
    passes.remove(1)
}

fn resource(layer: u32) -> worldrunner_render_post::ResourceRef {
    worldrunner_render_post::ResourceRef {
        name: KEPT,
        version: 0,
        mip: 0,
        layer,
    }
}

#[test]
fn the_segments_of_a_capture_plan_the_pass_the_first_one_completed_identically() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let mut completed = None;
    let mut replanned = None;
    rig.capture(
        |targets, frame| {
            completed = Some(writer(targets));
            rig.stage_layer_zero(frame);
        },
        |targets, frame| {
            replanned = Some(writer(targets));
            rig.stage_layer_zero(frame);
            Ok(())
        },
    )
    .unwrap();
    // The executor completes a prefix entry for the suffix only when the suffix lists it with
    // the same attachments, load included.
    let (completed, replanned) = (completed.unwrap(), replanned.unwrap());
    assert_eq!(replanned.color, completed.color);
}

#[test]
fn the_second_segment_of_a_capture_plans_against_the_state_the_frame_started_with() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    rig.capture(
        |_, frame| rig.stage_layer_zero(frame),
        |targets, _| {
            assert!(
                !targets.is_written(KEPT, 0),
                "the first segment's write is not visible to the plan"
            );
            assert!(!targets.view(resource(0)).unwrap().retained());
            assert!(!targets.view(resource(1)).unwrap().allocation_initialized());
            assert!(
                rig.store
                    .imports()
                    .iter()
                    .all(|(_, initial)| initial.is_none()),
                "the frame imports the target the way its capture did"
            );
            Ok(())
        },
    )
    .unwrap();
    assert!(rig.targets.is_written(KEPT, 0), "the next frame sees it");
}

#[test]
fn a_later_frame_sees_what_a_capture_published() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    rig.capture(|_, frame| rig.stage_layer_zero(frame), |_, _| Ok(()))
        .unwrap();
    rig.transaction(|targets| {
        assert!(targets.is_written(KEPT, 0));
        assert!(!targets.is_written(KEPT, 1));
        assert!(targets.view(resource(0)).unwrap().retained());
        assert!(targets.view(resource(1)).unwrap().allocation_initialized());
    });
    rig.capture(
        |targets, _| assert!(targets.is_written(KEPT, 0), "the next capture's prefix"),
        |targets, _| {
            assert!(targets.is_written(KEPT, 0), "the next capture's suffix");
            Ok(())
        },
    )
    .unwrap();
}

#[test]
fn a_capture_whose_suffix_fails_leaves_the_published_state_to_the_next_frame() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    let refused = rig.capture(
        |_, frame| rig.stage_layer_zero(frame),
        |targets, _| {
            assert!(!targets.is_written(KEPT, 0));
            Err(FrameError::MissingPass(
                worldrunner_render_post::PassEntry::new(PassSlot::Opaque),
            ))
        },
    );
    assert!(refused.is_err());
    // The first segment was submitted, so its write is real; no snapshot of the failed frame
    // answers for the frame after it.
    assert!(rig.targets.is_written(KEPT, 0));
    rig.transaction(|targets| assert!(targets.is_written(KEPT, 0)));
}

#[test]
fn a_transaction_sees_the_state_it_started_with_and_publishes_on_submission() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    rig.transaction(|targets| {
        assert!(!targets.is_written(KEPT, 0));
    });
    assert!(!rig.targets.is_written(KEPT, 0), "nothing was staged");
    let authority = rig.context.submission();
    let prepared = authority
        .prepare(rig.context.device(), |_, frame| {
            rig.stage_layer_zero(frame);
            assert!(!rig.targets.is_written(KEPT, 0), "staged, not published");
            Ok::<_, FrameError>(())
        })
        .unwrap();
    assert!(!rig.targets.is_written(KEPT, 0), "prepared, not submitted");
    prepared.submit().unwrap().index().unwrap();
    assert!(rig.targets.is_written(KEPT, 0), "submitted");
}

#[test]
fn snapshots_of_finished_frames_are_not_kept() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let rig = Rig::new(&[super::test_rig::kept_target()]);
    for _ in 0..3 {
        rig.capture(|_, frame| rig.stage_layer_zero(frame), |_, _| Ok(()))
            .unwrap();
    }
    rig.transaction(|_| ());
    let authority = rig.context.submission();
    authority
        .prepare(rig.context.device(), |_, frame| {
            rig.stage_layer_zero(frame);
            assert_eq!(
                super::frame_start::kept(),
                1,
                "only the frame in preparation keeps a snapshot"
            );
            Ok::<_, FrameError>(())
        })
        .unwrap()
        .cancel();
}

#[test]
fn retained_draw_identifies_its_submission_after_another_frame() {
    use worldrunner_render_gpu::submission::SubmissionAuthority;

    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    let record = || {
        let mut owner = None;
        let prepared = authority
            .prepare(&device, |_, frame| {
                owner = Some(frame.clone());
                Ok::<_, FrameError>(())
            })
            .unwrap();
        (prepared, owner.unwrap())
    };
    let (cancelled, dropped) = record();
    cancelled.cancel();
    let (first, draw) = record();
    assert_eq!(draw.submission_serial(), None);
    let image = first.submit().unwrap();
    assert_eq!(draw.submission_serial(), Some(image.serial()));
    let (second, later) = record();
    let next = second.submit().unwrap();
    next.index().unwrap();
    assert_ne!(image.serial(), next.serial());
    assert_eq!(later.submission_serial(), Some(next.serial()));
    assert_eq!(
        draw.submission_serial(),
        Some(image.serial()),
        "later submission relabelled a retained draw"
    );
    assert_eq!(dropped.submission_serial(), None);
}
#[test]
fn owned_capture_keeps_the_prefix_serial_when_the_suffix_is_cancelled_or_submitted() {
    use worldrunner_render_gpu::submission::SubmissionAuthority;

    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let authority = SubmissionAuthority::new(queue);
    for submit in [false, true] {
        let writes = CaptureWrites::new([], [], []).unwrap();
        let mut prefix = None;
        let first = authority
            .begin_capture(&device, writes, (), |_, frame, ()| {
                prefix = Some(frame.clone());
                Ok::<_, FrameError>(())
            })
            .unwrap();
        let prefix = prefix.unwrap();
        assert_eq!(prefix.submission_serial(), None);
        let continuation = first.submit().unwrap();
        let first_serial = prefix.submission_serial().unwrap();
        let mut suffix = None;
        let second = continuation
            .resume(
                &device,
                |_, _| Ok::<_, FrameError>(()),
                |_, frame, (), ()| {
                    assert!(prefix.same_frame(frame));
                    assert!(!prefix.same_transaction(frame));
                    suffix = Some(frame.clone());
                    Ok(())
                },
            )
            .unwrap();
        let suffix = suffix.unwrap();
        assert_eq!(suffix.submission_serial(), None);
        if submit {
            second
                .submit()
                .unwrap()
                .finish(&device, |_, _| Ok::<_, FrameError>(()))
                .unwrap();
            assert!(suffix.submission_serial().unwrap() > first_serial);
        } else {
            drop(second);
            authority.drain_captures(&device).unwrap();
            assert_eq!(suffix.submission_serial(), None);
        }
        assert_eq!(prefix.submission_serial(), Some(first_serial));
    }
}
