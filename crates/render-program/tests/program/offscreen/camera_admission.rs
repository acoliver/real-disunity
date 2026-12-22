//! A camera pass is authored again on every build, yet an unchanged one must be admitted from
//! its remembered checks, and a changed one must still be checked in full.

use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::contracts::encode_stats::{self, EncodeStats};
use worldrunner_render_program::ids::RendererId;
use worldrunner_render_program::unity::offscreen::frame::OffscreenFrame;
use worldrunner_render_program::unity::offscreen::{BuildKind, BuildOffer, OffscreenOperations};

use super::camera::{CAMERA, LEFT, TARGET, halves};
use super::rig::{Rig, layer};
use crate::common::Gpu;

const BOTH: u32 = (1 << LEFT) | (1 << 2);

fn noop() -> Rig {
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    Rig::on(Gpu {
        device,
        authority: SubmissionAuthority::new(queue),
    })
}

/// Builds `frame`, admits it and encodes it as one frame of the rig, and returns what admission
/// and the encode did.
fn run_frame(rig: &mut Rig, frame: &OffscreenFrame) -> EncodeStats {
    let operations = rig.build(frame).unwrap();
    admit_and_encode(rig, operations)
}

/// As [`run_frame`], built as work of `kind`.
fn run_kind(rig: &mut Rig, frame: &OffscreenFrame, kind: BuildKind) -> EncodeStats {
    let operations = rig
        .state
        .build_offer(
            &mut rig.runtime,
            &rig.arena,
            frame,
            BuildOffer {
                kind,
                record_offset: 0,
                record_slots: None,
                retain_selections: false,
                replay: None,
            },
            None,
        )
        .map_err(|refusal| refusal.error)
        .unwrap();
    admit_and_encode(rig, operations)
}

fn admit_and_encode(rig: &Rig, operations: OffscreenOperations) -> EncodeStats {
    let authority = rig.gpu.authority.clone();
    let encoder = authority.begin(&rig.gpu.device).unwrap();
    encode_stats::take();
    let admitted = operations.into_pending().admit(&encoder).unwrap();
    admitted
        .prepare_authored(encoder)
        .unwrap()
        .submit()
        .unwrap()
        .index()
        .unwrap();
    encode_stats::take()
}

fn packet_counts(stats: &EncodeStats) -> (usize, usize) {
    (stats.draws_fresh_checked, stats.draws_packet_reused)
}

fn only_draw_op(stats: &EncodeStats) -> (usize, usize, usize, usize) {
    (
        stats.operations_reused,
        stats.draw_ops_fresh,
        stats.draw_ops_unremembered,
        stats.draw_ops_changed,
    )
}

#[test]
fn an_unchanged_camera_pass_hits_the_admit_memo_from_the_third_build() {
    let mut rig = noop();
    let frame = halves(&mut rig, BOTH);
    let stats: Vec<_> = (0..5).map(|_| run_frame(&mut rig, &frame)).collect();

    // The rig checks each frame's operations twice (admit, then prepare), so the first build
    // sees the camera pass fresh and then unremembered; the second admission remembers it.
    assert_eq!(only_draw_op(&stats[0]), (0, 1, 1, 0), "{:?}", stats[0]);
    // On the second build, admission checks both packets and prepare reuses them.
    assert_eq!(packet_counts(&stats[0]), (0, 0));
    assert_eq!(packet_counts(&stats[1]), (2, 2), "{:?}", stats[1]);
    for steady in &stats[2..] {
        let (reused, fresh, unremembered, changed) = only_draw_op(steady);
        assert_eq!((fresh, unremembered, changed), (0, 0, 0), "{steady:?}");
        assert!(reused >= 1, "{steady:?}");
        assert_eq!(steady.draws_validated, 0, "{steady:?}");
        assert_eq!(packet_counts(steady), (0, 4), "{steady:?}");
    }
}

#[test]
fn a_camera_pass_with_a_different_draw_list_is_checked_in_full_and_not_replayed_from_a_bundle() {
    let mut rig = noop();
    let mut frame = halves(&mut rig, BOTH);
    let stats: Vec<_> = (0..5).map(|_| run_frame(&mut rig, &frame)).collect();
    // The second encode records the pass's bundle and later encodes execute it.
    assert_eq!(stats[1].bundles_built, 1, "{:?}", stats[1]);
    assert_eq!(stats[4].bundles_executed, 1, "{:?}", stats[4]);
    assert_eq!(stats[4].draws_recorded, 0, "{:?}", stats[4]);

    frame.cameras.get_mut(&CAMERA).unwrap().culling_mask = 1 << LEFT;
    // The changed pass misses its memo and is checked in full; the same frame's second check
    // then finds the changed pass remembered.
    let changed = run_frame(&mut rig, &frame);
    let (_, fresh, _, misses) = only_draw_op(&changed);
    assert_eq!((fresh, misses), (0, 1), "{changed:?}");
    // The changed pass is checked in full on admission; the prepare then reuses the
    // operation and checks its one distinct draw fresh.
    assert_eq!(changed.draws_validated, 1, "{changed:?}");
    assert_eq!(packet_counts(&changed), (1, 0), "{changed:?}");
    assert_eq!(changed.bundles_executed, 0, "{changed:?}");
    assert_eq!(changed.draws_recorded, 1, "{changed:?}");

    let settled = run_frame(&mut rig, &frame);
    assert_eq!(only_draw_op(&settled).3, 0, "{settled:?}");
    assert_eq!(settled.draws_validated, 0, "{settled:?}");
    // Admission and prepare each hit the packet memo of the changed pass's one draw.
    assert_eq!(packet_counts(&settled), (0, 2), "{settled:?}");
}

fn image(rig: &mut Rig, frame: &OffscreenFrame) -> Vec<u8> {
    rig.run(frame, &[(TARGET, 0, 0)]).unwrap().remove(0)
}

#[test]
fn camera_frames_after_a_memoized_run_match_a_cold_rig_for_a_changed_list_and_a_changed_value() {
    let mut rig = Rig::new();
    let mut frame = halves(&mut rig, BOTH);
    for _ in 0..4 {
        image(&mut rig, &frame);
    }

    let mut value = frame.clone();
    value.renderers.get_mut(&RendererId(1)).unwrap().per_draw =
        std::sync::Arc::new(layer(&[("_Place", [0.25, 1.0, -0.25, 0.0])]));
    let warm = image(&mut rig, &value);
    let mut cold = Rig::new();
    let cold_frame = {
        let mut cold_frame = halves(&mut cold, BOTH);
        cold_frame.renderers = value.renderers.clone();
        cold_frame
    };
    assert_eq!(warm, image(&mut cold, &cold_frame), "changed value");

    frame.cameras.get_mut(&CAMERA).unwrap().culling_mask = 1 << LEFT;
    encode_stats::take();
    let warm = image(&mut rig, &frame);
    let stats = encode_stats::take();
    assert_eq!(stats.draw_ops_changed, 1, "{stats:?}");
    let mut cold = Rig::new();
    let cold_frame = halves(&mut cold, 1 << LEFT);
    assert_eq!(warm, image(&mut cold, &cold_frame), "changed list");
}

#[test]
fn a_synchronous_build_between_ordinary_ones_keeps_their_camera_memo() {
    let mut rig = noop();
    let frame = halves(&mut rig, BOTH);
    // The synchronous segment draws its camera pass, under the same operation id, with another
    // mask, so it uses none of the ordinary build's checked draws. A set of them shared with the
    // segment is swept by its end, and the next ordinary build checks its draws again and is
    // admitted as changed.
    let segment = halves(&mut rig, 1 << LEFT);
    for _ in 0..3 {
        run_kind(&mut rig, &frame, BuildKind::Ordinary);
    }
    run_kind(&mut rig, &segment, BuildKind::Sync);
    let after = run_kind(&mut rig, &frame, BuildKind::Ordinary);
    let (reused, fresh, unremembered, changed) = only_draw_op(&after);
    assert_eq!((fresh, unremembered, changed), (0, 0, 0), "{after:?}");
    assert!(reused >= 1, "{after:?}");
    assert_eq!(after.draws_validated, 0, "{after:?}");
    assert_eq!(packet_counts(&after), (0, 4), "{after:?}");
}
