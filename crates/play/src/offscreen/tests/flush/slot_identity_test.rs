//! Survivor slots keep their identity when a segment refuses a copy: a draw
//! that changes only its target, or only a neighbour's slot, must not be served
//! from the other slot. Every count below comes from the real synchronous
//! build over one adapted frame.

use std::sync::Arc;

use worldrunner_render_program::ids::TextureId;

use super::super::segment_recovery::adapt;
use super::{OffscreenFrame, OffscreenHost, Record, Report};
use crate::offscreen::tests::flush::{HEIGHT, camera_and_renderer, host, record_render};
use crate::offscreen::tests::gpu::target;
use crate::offscreen::tests::support::{snapshot, world};

/// The two camera renders of one adapted frame, one draw per record.
struct Draws {
    records: [Record; 2],
    targets: [TextureId; 2],
}

struct Observation {
    kept: usize,
    report: Report,
    counts: (u64, u64),
    emitted: Vec<(TextureId, usize)>,
    omitted: Vec<(TextureId, usize)>,
}

fn two_draws(frame: &OffscreenFrame) -> Draws {
    let mut records = Vec::new();
    let mut cameras = Vec::new();
    let mut targets = Vec::new();
    for record in &frame.records {
        if let Record::CameraRender { camera, target, .. } = record {
            records.push(record.clone());
            cameras.push(*camera);
            targets.push(*target);
        }
    }
    assert_eq!(records.len(), 2, "one draw per camera record");
    assert_eq!(
        cameras[0], cameras[1],
        "both draws use the same adapted camera"
    );
    assert_ne!(targets[0], targets[1], "the two targets must differ");
    Draws {
        records: [records[0].clone(), records[1].clone()],
        targets: [targets[0], targets[1]],
    }
}

fn neutral() -> Record {
    Record::Globals(Arc::default())
}

fn copy_mismatch(frame: &mut OffscreenFrame, source: TextureId, target: TextureId) -> Record {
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

fn matching_copy(frame: &mut OffscreenFrame, source: TextureId, target: TextureId) -> Record {
    let mut spec = frame
        .render_textures
        .iter()
        .find(|spec| spec.id == source)
        .unwrap()
        .clone();
    spec.id = target;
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

fn copy_region(source: TextureId, target: TextureId, extent: [u32; 2]) -> Record {
    Record::CopyTextureRegion {
        source,
        source_element: 0,
        source_mip: 0,
        source_origin: [0, 0],
        target,
        target_element: 0,
        target_mip: 0,
        target_origin: [0, 0],
        extent,
    }
}

/// Builds and observes the emitted camera draws before the operations are dropped.
fn offer(
    host: &mut OffscreenHost,
    frame: &mut OffscreenFrame,
    records: Vec<Record>,
) -> Observation {
    offer_at(host, frame, records, 1)
}

fn offer_at(
    host: &mut OffscreenHost,
    frame: &mut OffscreenFrame,
    records: Vec<Record>,
    offset: usize,
) -> Observation {
    let before = host.test_runtime_stats();
    let mut report = Report::default();
    let (operations, kept) = host
        .build_segment(frame, records, offset, &mut report)
        .unwrap();
    let camera_draws = operations.camera_draws();
    let emitted = camera_draws
        .iter()
        .map(|draw| (draw.target, draw.drawn))
        .collect();
    let omitted = camera_draws
        .iter()
        .map(|draw| (draw.target, draw.left_out()))
        .collect();
    let after = host.test_runtime_stats();
    Observation {
        kept,
        report,
        counts: (
            after.plans_selected - before.plans_selected,
            after.plans_reused - before.plans_reused,
        ),
        emitted,
        omitted,
    }
}

fn fixture() -> (tempfile::TempDir, OffscreenHost, OffscreenFrame, Draws) {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let mut world = world();
    let first = target(&mut world, HEIGHT);
    let second = target(&mut world, HEIGHT);
    assert_ne!(first, second);
    let (camera, _) = camera_and_renderer(&mut world, "camera");
    record_render(&mut world, camera, first);
    record_render(&mut world, camera, second);
    let frame = adapt(&mut host, &snapshot(&mut world)).frame;
    let draws = two_draws(&frame);
    (directory, host, frame, draws)
}

fn assert_draw_outcomes(observation: &Observation, targets: [(TextureId, usize); 2]) {
    assert_eq!(observation.kept, 2);
    assert_eq!(observation.emitted, targets);
    assert_eq!(observation.omitted, [(targets[0].0, 0), (targets[1].0, 0)]);
}

fn assert_clean(observation: &Observation, targets: [(TextureId, usize); 2]) {
    assert_draw_outcomes(observation, targets);
    assert!(observation.report.failures.is_empty());
    assert!(observation.report.skipped_by_kind.is_empty());
}

#[test]
fn changed_middle_slot_reuses_only_the_unchanged_slot() {
    let (_directory, mut host, mut frame, draws) = fixture();
    let (a, b) = (draws.records[0].clone(), draws.records[1].clone());
    let seed = offer(&mut host, &mut frame, vec![a.clone(), neutral(), b.clone()]);
    let recovery = offer(&mut host, &mut frame, vec![a.clone(), neutral(), b.clone()]);
    let changed = offer(&mut host, &mut frame, vec![a.clone(), neutral(), a.clone()]);
    let restored = offer(&mut host, &mut frame, vec![a, neutral(), b]);
    let expected = [(draws.targets[0], 1), (draws.targets[1], 1)];

    assert_clean(&seed, expected);
    assert_clean(&recovery, expected);
    assert_eq!(seed.counts, (2, 0));
    assert_eq!(recovery.counts, (0, 2));
    assert_clean(&changed, [(draws.targets[0], 1), (draws.targets[0], 1)]);
    assert_eq!(changed.counts, (1, 1));
    // Restoring B reuses A and repacks only the second slot.
    assert_clean(&restored, expected);
    assert_eq!(restored.counts, (1, 1));
}

#[test]
fn refusal_keeps_surviving_draws_on_their_original_slots() {
    let (_directory, mut host, mut frame, draws) = fixture();
    let (a, b) = (draws.records[0].clone(), draws.records[1].clone());
    let seed = offer(&mut host, &mut frame, vec![a.clone(), neutral(), b.clone()]);
    let warm = offer(&mut host, &mut frame, vec![a.clone(), neutral(), b.clone()]);
    let bad = copy_mismatch(&mut frame, draws.targets[0], TextureId(91));
    let refusal = offer(&mut host, &mut frame, vec![a.clone(), bad, b.clone()]);
    let clean = offer(&mut host, &mut frame, vec![a, neutral(), b]);
    let expected = [(draws.targets[0], 1), (draws.targets[1], 1)];

    assert_clean(&seed, expected);
    assert_clean(&warm, expected);
    assert_eq!(seed.counts, (2, 0));
    assert_eq!(warm.counts, (0, 2));
    assert_draw_outcomes(&refusal, expected);
    assert_eq!(
        refusal
            .report
            .failures
            .get("record:CopyTexture:CopyMismatch"),
        Some(&1)
    );
    assert_eq!(refusal.report.failures.len(), 1);
    assert!(refusal.report.skipped_by_kind.is_empty());
    assert_eq!(
        (refusal.report.phases.refusals, refusal.report.phases.probes),
        (1, 1)
    );
    assert_clean(&clean, expected);
    assert_eq!((refusal.counts, clean.counts), ((0, 3), (0, 2)));
}

fn check_trailing_refusals(copies: usize) {
    let (_directory, mut host, mut frame, draws) = fixture();
    let [a, b] = draws.records;
    let records = vec![a, neutral(), b];
    let seed = offer(&mut host, &mut frame, records.clone());
    let warm = offer(&mut host, &mut frame, records.clone());
    let mut with_copies = records.clone();
    for id in [TextureId(91), TextureId(92)].into_iter().take(copies) {
        with_copies.push(copy_mismatch(&mut frame, draws.targets[0], id));
    }
    let refusal = offer(&mut host, &mut frame, with_copies);
    let clean = offer(&mut host, &mut frame, records);
    let expected = [(draws.targets[0], 1), (draws.targets[1], 1)];
    assert_clean(&seed, expected);
    assert_clean(&warm, expected);
    assert_eq!(seed.counts, (2, 0));
    assert_eq!(warm.counts, (0, 2));
    assert_draw_outcomes(&refusal, expected);
    assert_eq!(refusal.report.failures.len(), 1);
    assert_eq!(
        refusal
            .report
            .failures
            .get("record:CopyTexture:CopyMismatch"),
        Some(&copies)
    );
    assert_eq!(
        (refusal.report.phases.refusals, refusal.report.phases.probes),
        (1, copies)
    );
    assert_clean(&clean, expected);
    assert_eq!(
        (refusal.counts, clean.counts),
        ((0, 2 * (copies as u64 + 1)), (0, 2))
    );
}

#[test]
fn trailing_refusal_keeps_surviving_draws_on_their_original_slots() {
    check_trailing_refusals(1);
}

#[test]
fn several_trailing_refusals_keep_surviving_draws_on_their_original_slots() {
    check_trailing_refusals(2);
}

#[test]
fn refusing_every_record_builds_an_empty_segment() {
    let (_directory, mut host, mut frame, draws) = fixture();
    let first = copy_mismatch(&mut frame, draws.targets[0], TextureId(91));
    let second = copy_mismatch(&mut frame, draws.targets[0], TextureId(92));
    let refusal = offer(&mut host, &mut frame, vec![first, second]);

    assert_eq!(refusal.kept, 0);
    assert!(refusal.emitted.is_empty());
    assert_eq!(
        refusal
            .report
            .failures
            .get("record:CopyTexture:CopyMismatch"),
        Some(&2)
    );
    assert_eq!(refusal.report.failures.len(), 1);
    assert_eq!(
        (refusal.report.phases.refusals, refusal.report.phases.probes),
        (1, 2)
    );
}

#[test]
fn successful_copy_replacing_a_warm_draw_invalidates_its_slot() {
    let (_directory, mut host, mut frame, draws) = fixture();
    let a = draws.records[0].clone();
    let warm = offer_at(&mut host, &mut frame, vec![a.clone()], 1);
    assert_eq!(warm.counts, (1, 0));
    let again = offer_at(&mut host, &mut frame, vec![a.clone()], 1);
    assert_eq!(again.counts, (0, 1));
    let other = matching_copy(&mut frame, draws.targets[1], TextureId(91));
    let replaced = offer_at(&mut host, &mut frame, vec![other], 1);
    assert_eq!(replaced.kept, 1);
    assert!(replaced.report.failures.is_empty());
    assert_eq!(replaced.report.phases.refusals, 0);
    let restored = offer_at(&mut host, &mut frame, vec![a], 1);
    assert_eq!(
        restored.counts,
        (1, 0),
        "a successful copy must invalidate the slot it replaced"
    );
}

#[test]
fn refused_copy_replacing_a_warm_draw_preserves_its_reuse() {
    let (_directory, mut host, mut frame, draws) = fixture();
    let a = draws.records[0].clone();
    let warm = offer_at(&mut host, &mut frame, vec![a.clone()], 1);
    assert_eq!(warm.counts, (1, 0));
    let bad = copy_mismatch(&mut frame, draws.targets[0], TextureId(91));
    let refusal = offer_at(&mut host, &mut frame, vec![bad], 1);
    assert_eq!(refusal.kept, 0);
    let restored = offer_at(&mut host, &mut frame, vec![a], 1);
    assert_eq!(
        restored.counts,
        (0, 1),
        "a refused copy must leave the warm slot untouched"
    );
}

#[test]
fn successful_copy_region_replacing_a_warm_draw_invalidates_its_slot() {
    let (_directory, mut host, mut frame, draws) = fixture();
    let a = draws.records[0].clone();
    let warm = offer_at(&mut host, &mut frame, vec![a.clone()], 1);
    assert_eq!(warm.counts, (1, 0));
    let region = copy_region(draws.targets[1], draws.targets[0], [4, 4]);
    let replaced = offer_at(&mut host, &mut frame, vec![region], 1);
    assert_eq!(replaced.kept, 1);
    assert!(replaced.report.failures.is_empty());
    assert_eq!(replaced.report.phases.refusals, 0);
    let restored = offer_at(&mut host, &mut frame, vec![a], 1);
    assert_eq!(
        restored.counts,
        (1, 0),
        "a successful region copy must invalidate the slot it replaced"
    );
}

#[test]
fn refused_copy_region_replacing_a_warm_draw_preserves_its_reuse() {
    let (_directory, mut host, mut frame, draws) = fixture();
    let a = draws.records[0].clone();
    let warm = offer_at(&mut host, &mut frame, vec![a.clone()], 1);
    assert_eq!(warm.counts, (1, 0));
    let bad = copy_region(draws.targets[1], draws.targets[0], [u32::MAX, 4]);
    let refusal = offer_at(&mut host, &mut frame, vec![bad], 1);
    assert_eq!(refusal.kept, 0);
    assert_eq!(refusal.report.failures.len(), 1);
    assert_eq!(
        refusal
            .report
            .failures
            .get("record:CopyTextureRegion:CopyMismatch"),
        Some(&1)
    );
    assert_eq!(refusal.report.phases.refusals, 1);
    let restored = offer_at(&mut host, &mut frame, vec![a], 1);
    assert_eq!(restored.counts, (0, 1));
}

#[test]
fn successful_mips_replacing_a_warm_draw_invalidates_its_slot() {
    let (_directory, mut host, mut frame, draws) = fixture();
    let a = draws.records[0].clone();
    let warm = offer_at(&mut host, &mut frame, vec![a.clone()], 1);
    assert_eq!(warm.counts, (1, 0));
    let replaced = offer_at(
        &mut host,
        &mut frame,
        vec![Record::GenerateMips {
            texture: draws.targets[1],
        }],
        1,
    );
    assert_eq!(replaced.kept, 1);
    assert!(replaced.report.failures.is_empty());
    assert_eq!(replaced.report.phases.refusals, 0);
    let restored = offer_at(&mut host, &mut frame, vec![a], 1);
    assert_eq!(
        restored.counts,
        (1, 0),
        "a successful mips generation must invalidate the slot it replaced"
    );
}
