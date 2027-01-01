//! A refusal in the first part of a split synchronous flush, then the immediate clean rebuild
//! of that same first part: the surviving draw must stay on its original slot, so the follow-up
//! reuses both draws and selects nothing fresh.

use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::unity::offscreen::frame::{OffscreenFrame, Record};
use worldrunner_world_simulation::graphics::{OffscreenWork, PropertyValue};

use super::super::{parts, segment_recovery};
use crate::offscreen::tests::flush::{HEIGHT, camera_and_renderer, host, record_render};
use crate::offscreen::tests::gpu::target;
use crate::offscreen::tests::support::{snapshot, world};
use crate::offscreen::{Adapted, OffscreenHost, Report};

/// One camera, one renderer and four renders over two neutral Globals records:
/// `[Globals, draw, draw, draw, Globals, draw]`, each draw bound 1.
fn fixture() -> (tempfile::TempDir, OffscreenHost, Adapted) {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let mut world = world();
    let height = target(&mut world, HEIGHT);
    let (camera, _) = camera_and_renderer(&mut world, "camera");
    world
        .record_offscreen(OffscreenWork::SetGlobal(PropertyValue::Float(
            "_Prefix".into(),
            1.0,
        )))
        .unwrap();
    record_render(&mut world, camera, height);
    record_render(&mut world, camera, height);
    record_render(&mut world, camera, height);
    world
        .record_offscreen(OffscreenWork::SetGlobal(PropertyValue::Float(
            "_Prefix".into(),
            2.0,
        )))
        .unwrap();
    record_render(&mut world, camera, height);
    let adapted = segment_recovery::adapt(&mut host, &snapshot(&mut world));
    (directory, host, adapted)
}

fn counters(host: &OffscreenHost) -> (u64, u64) {
    let stats = host.test_runtime_stats();
    (stats.plans_selected, stats.plans_reused)
}

/// Builds one part through the frozen `build_segment` caller and submits it.
fn build_part(
    host: &mut OffscreenHost,
    frame: &mut OffscreenFrame,
    segment: Vec<Record>,
    offset: usize,
) -> Observation {
    let before = counters(host);
    let mut report = Report::default();
    let (operations, kept) = host
        .build_segment(frame, segment, offset, &mut report)
        .unwrap();
    let camera_draws = operations.camera_draws();
    let draws = camera_draws
        .iter()
        .map(|draw| (draw.target, draw.drawn))
        .collect();
    let omitted = camera_draws
        .iter()
        .map(worldrunner_render_program::unity::offscreen::CameraDraws::left_out)
        .collect();
    host.submit(Some(operations), None, None, None, false)
        .unwrap();
    Observation {
        delta: (counters(host).0 - before.0, counters(host).1 - before.1),
        draws,
        omitted,
        kept,
        report,
    }
}

struct Observation {
    delta: (u64, u64),
    draws: Vec<(TextureId, usize)>,
    omitted: Vec<usize>,
    kept: usize,
    report: Report,
}

fn mismatched_copy(frame: &mut OffscreenFrame, source: TextureId, target: TextureId) -> Record {
    let mut spec = frame
        .render_textures
        .iter()
        .find(|spec| spec.id == source)
        .unwrap()
        .clone();
    spec.id = target;
    spec.size[0] *= 2;
    frame.render_textures.push(spec);
    Record::CopyTexture {
        source,
        source_element: 0,
        source_mip: 0,
        target,
        target_element: 0,
        target_mip: 0,
    }
}

fn assert_refusal_reuses_surviving_draw(refusal: &Observation, source: TextureId) {
    assert_eq!(refusal.kept, 1, "the surviving draw is kept");
    assert_eq!(
        refusal.draws,
        [(source, 1)],
        "the surviving draw is emitted"
    );
    assert_eq!(
        refusal.report.failures.len(),
        1,
        "{:?}",
        refusal.report.failures
    );
    assert_eq!(
        refusal
            .report
            .failures
            .get("record:CopyTexture:CopyMismatch"),
        Some(&1)
    );
    assert_eq!(
        (refusal.report.phases.refusals, refusal.report.phases.probes),
        (1, 1)
    );
    assert_eq!(
        refusal.delta,
        (0, 1),
        "refusal rebuild reuses the surviving draw"
    );
}

fn assert_clean_retry_reuses_both_draws(followup: &Observation, source: TextureId) {
    assert!(
        followup.report.failures.is_empty(),
        "{:?}",
        followup.report.failures
    );
    assert_eq!(followup.kept, 2, "both draws kept");
    assert_eq!(
        followup.draws,
        [(source, 1), (source, 1)],
        "two emitted draws"
    );
    assert_eq!(followup.omitted, [0, 0]);
    assert_eq!(
        followup.delta,
        (0, 2),
        "immediate clean first-part rebuild after the retry reuses both draws"
    );
}

#[test]
fn first_part_retry_followup_reuses_both_draws_on_original_slots() {
    let (_directory, mut host, mut adapted) = fixture();
    let records = adapted.frame.records.clone();
    assert_eq!(records.len(), 6);
    assert!(matches!(records[0], Record::Globals(_)));
    assert!(matches!(records[4], Record::Globals(_)));
    assert!(
        records[1..=3]
            .iter()
            .all(|record| matches!(record, Record::CameraRender { .. }))
    );
    assert!(matches!(records[5], Record::CameraRender { .. }));
    let parts = parts::split(&adapted.frame, &records, 0..records.len(), 2);
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].range, 0..3);
    assert_eq!(parts[1].range, 3..6);
    let (second, second_offset) = parts[1].segment(&records);
    assert_eq!(second_offset, 2);
    let (_, source) = segment_recovery::camera_record(&adapted.frame);
    let bad = mismatched_copy(&mut adapted.frame, source, TextureId(91));
    let mut refused_first = records[..3].to_vec();
    refused_first[1] = bad;
    assert!(matches!(refused_first[1], Record::CopyTexture { .. }));

    let first_seed = build_part(&mut host, &mut adapted.frame, records[..3].to_vec(), 0);
    let second_seed = build_part(&mut host, &mut adapted.frame, second, second_offset);
    assert_eq!(first_seed.delta, (2, 0), "first seed");
    assert_eq!(second_seed.delta, (2, 0), "second seed");
    assert_eq!(first_seed.draws, [(source, 1), (source, 1)]);
    assert_eq!(second_seed.draws, [(source, 1), (source, 1)]);

    let refusal = build_part(&mut host, &mut adapted.frame, refused_first, 0);
    assert_refusal_reuses_surviving_draw(&refusal, source);
    let followup = build_part(&mut host, &mut adapted.frame, records[..3].to_vec(), 0);
    assert_clean_retry_reuses_both_draws(&followup, source);
    host.settle();
}

#[test]
fn authored_globals_at_nonzero_slot_invalidate_the_replaced_draw() {
    let (_directory, mut host, mut adapted) = fixture();
    let records = adapted.frame.records.clone();
    let globals = records[0].clone();
    let draw = records[1].clone();
    let worldrunner_render_program::unity::offscreen::frame::Record::Globals(state) = &globals
    else {
        unreachable!()
    };
    adapted.frame.globals = std::sync::Arc::clone(state);

    for slot in [2, 3] {
        let first = build_part(&mut host, &mut adapted.frame, vec![draw.clone()], slot);
        assert_eq!(first.delta.0, 1, "warm slot {slot}");
        let second = build_part(&mut host, &mut adapted.frame, vec![draw.clone()], slot);
        assert_eq!(second.delta.1, 1, "warm slot {slot}");
    }

    let authored = build_part(
        &mut host,
        &mut adapted.frame,
        vec![globals, draw.clone(), draw.clone()],
        2,
    );
    assert_eq!(
        authored.delta,
        (1, 1),
        "authored globals must invalidate only the draw at slot 2"
    );
    let replaced = build_part(&mut host, &mut adapted.frame, vec![draw.clone()], 2);
    assert_eq!(replaced.delta, (1, 0), "slot 2 was replaced");
    let retained = build_part(&mut host, &mut adapted.frame, vec![draw], 3);
    assert_eq!(retained.delta, (0, 1), "slot 3 remains warm");
    host.settle();
}

#[test]
fn authored_globals_with_a_different_length_leave_the_adjacent_split_slot_warm() {
    let (_directory, mut host, mut adapted) = fixture();
    let records = adapted.frame.records[..4].to_vec();
    let globals = records[0].clone();
    let a = records[1].clone();
    let b = records[2].clone();
    let parts = parts::split(&adapted.frame, &records, 2..4, 2);
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].range, 2..4);
    let (second, second_offset) = parts[0].segment(&records);
    assert_eq!(second_offset, 1);

    let first = build_part(&mut host, &mut adapted.frame, records[..2].to_vec(), 0);
    assert_eq!(first.delta, (1, 0), "A seeds absolute slot 1");
    let synthetic = build_part(&mut host, &mut adapted.frame, second, second_offset);
    assert_eq!(synthetic.delta, (2, 0), "the synthetic part seeds B and C");
    let retained_a = build_part(&mut host, &mut adapted.frame, vec![a.clone()], 1);
    assert_eq!(retained_a.delta, (0, 1), "the synthetic part preserves A");

    let authored = build_part(&mut host, &mut adapted.frame, vec![globals, b.clone()], 1);
    assert_eq!(
        authored.delta,
        (0, 1),
        "authored Globals leaves B at absolute slot 2 warm"
    );
    let retained_b = build_part(&mut host, &mut adapted.frame, vec![b], 2);
    assert_eq!(
        retained_b.delta,
        (0, 1),
        "B at absolute slot 2 remains warm"
    );
    let replaced_a = build_part(&mut host, &mut adapted.frame, vec![a], 1);
    assert_eq!(replaced_a.delta, (1, 0), "A at absolute slot 1 is fresh");
    host.settle();
}

#[test]
fn refused_copy_after_authored_globals_preserves_the_following_slot() {
    let (_directory, mut host, mut adapted) = fixture();
    let records = adapted.frame.records[..4].to_vec();
    let globals = records[0].clone();
    let b = records[2].clone();
    let (_, source) = segment_recovery::camera_record(&adapted.frame);
    let bad = mismatched_copy(&mut adapted.frame, source, TextureId(91));
    let parts = parts::split(&adapted.frame, &records, 2..4, 2);
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].range, 2..4);
    let (second, second_offset) = parts[0].segment(&records);
    let seeded = build_part(&mut host, &mut adapted.frame, second, second_offset);
    assert_eq!(
        seeded.delta,
        (2, 0),
        "B and C warm at absolute slots 2 and 3"
    );

    let refusal = build_part(&mut host, &mut adapted.frame, vec![globals, bad], 1);
    assert_eq!(refusal.report.failures.len(), 1);
    assert_eq!(
        refusal
            .report
            .failures
            .get("record:CopyTexture:CopyMismatch"),
        Some(&1)
    );
    let retained_b = build_part(&mut host, &mut adapted.frame, vec![b], 2);
    assert_eq!(retained_b.delta, (0, 1), "refusal preserves B at slot 2");
    host.settle();
}

#[test]
fn compacted_second_part_retry_leaves_first_part_draw_retained() {
    let (_directory, mut host, mut adapted) = fixture();
    let records = adapted.frame.records.clone();
    let globals = records[0].clone();
    let a = records[1].clone();
    let b = records[2].clone();
    let (_, source) = segment_recovery::camera_record(&adapted.frame);
    let bad = mismatched_copy(&mut adapted.frame, source, TextureId(91));
    let run = vec![globals.clone(), a.clone(), b.clone(), bad];
    let parts = parts::split(&adapted.frame, &run, 0..run.len(), 1);
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].range, 0..2);
    assert_eq!(parts[1].range, 2..4);
    let (second, second_offset) = parts[1].segment(&run);
    assert_eq!(second_offset, 1);
    assert_eq!(second.len(), 3);

    let seed = build_part(
        &mut host,
        &mut adapted.frame,
        vec![globals.clone(), a.clone()],
        0,
    );
    assert_eq!(seed.delta, (1, 0), "seed");
    let refusal = build_part(&mut host, &mut adapted.frame, second, second_offset);
    assert_eq!(refusal.kept, 1, "the surviving draw is kept");
    assert_eq!(refusal.draws, [(source, 1)]);
    assert_eq!(
        refusal
            .report
            .failures
            .get("record:CopyTexture:CopyMismatch"),
        Some(&1)
    );
    let followup = build_part(&mut host, &mut adapted.frame, vec![globals, a], 0);
    assert_eq!(
        followup.delta,
        (0, 1),
        "compacted retry must not clobber the first part draw"
    );
    assert_eq!(followup.kept, 1);
    host.settle();
}

#[test]
fn compacted_retry_with_noncontiguous_ordinals_leaves_first_part_draw_retained() {
    let (_directory, mut host, mut adapted) = fixture();
    let records = adapted.frame.records.clone();
    let globals = records[0].clone();
    let a = records[1].clone();
    let b = records[2].clone();
    let (_, source) = segment_recovery::camera_record(&adapted.frame);
    let bad = mismatched_copy(&mut adapted.frame, source, TextureId(91));
    // The second part is [bad, B]: dropping `bad` leaves ordinals [0, 2] over the prefixed
    // segment [G, bad, B], so the surviving draw maps through a noncontiguous ordinal.
    let run = vec![globals.clone(), a.clone(), bad, b.clone()];
    let parts = parts::split(&adapted.frame, &run, 0..run.len(), 0);
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].range, 0..2);
    assert_eq!(parts[1].range, 2..4);
    let (second, second_offset) = parts[1].segment(&run);
    assert_eq!(second_offset, 1);
    assert_eq!(second.len(), 3);

    let seed = build_part(
        &mut host,
        &mut adapted.frame,
        vec![globals.clone(), a.clone()],
        0,
    );
    assert_eq!(seed.delta, (1, 0), "seed");
    let refusal = build_part(&mut host, &mut adapted.frame, second, second_offset);
    assert_eq!(refusal.kept, 1, "the surviving draw is kept");
    assert_eq!(refusal.draws, [(source, 1)]);
    assert_eq!(
        refusal
            .report
            .failures
            .get("record:CopyTexture:CopyMismatch"),
        Some(&1)
    );
    let followup = build_part(&mut host, &mut adapted.frame, vec![globals, a], 0);
    assert_eq!(
        followup.delta,
        (0, 1),
        "noncontiguous compacted retry must not clobber the first part draw"
    );
    assert_eq!(followup.kept, 1);
    host.settle();
}
