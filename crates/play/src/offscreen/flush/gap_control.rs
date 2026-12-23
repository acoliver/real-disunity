//! Retained selections survive two isolated copy refusals between three camera draws.

use std::sync::Arc;

use worldrunner_render_program::ids::TextureId;
use worldrunner_render_program::unity::offscreen::{BuildKind, BuildOffer, OffscreenError};

use super::super::{
    FlushError, OffscreenFrame, OffscreenHost, OffscreenOperations, Record, Report,
};
use crate::offscreen::tests::flush::{HEIGHT, camera_and_renderer, host, record_render};
use crate::offscreen::tests::gpu::target;
use crate::offscreen::tests::support::{snapshot, world};

struct Built {
    result: Result<(OffscreenOperations, usize), FlushError>,
    report: Report,
    selected: u64,
    reused: u64,
}

fn build(host: &mut OffscreenHost, frame: &mut OffscreenFrame, records: Vec<Record>) -> Built {
    let before = host.test_runtime_stats();
    let mut report = Report::default();
    let result = host.build_segment(frame, records, 11, &mut report);
    let after = host.test_runtime_stats();
    Built {
        result,
        report,
        selected: after.plans_selected - before.plans_selected,
        reused: after.plans_reused - before.plans_reused,
    }
}

fn fixture() -> (tempfile::TempDir, OffscreenHost, OffscreenFrame, Record) {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path());
    let mut world = world();
    let height = target(&mut world, HEIGHT);
    let (camera, _) = camera_and_renderer(&mut world, "camera");
    record_render(&mut world, camera, height);
    let adapted = super::super::segment_recovery::adapt(&mut host, &snapshot(&mut world));
    let (camera, target) = super::super::segment_recovery::camera_record(&adapted.frame);
    let draw = Record::CameraRender { camera, target };
    (directory, host, adapted.frame, draw)
}

fn good_offer(draw: &Record) -> Vec<Record> {
    vec![
        draw.clone(),
        Record::Globals(Arc::default()),
        draw.clone(),
        Record::Globals(Arc::default()),
        draw.clone(),
    ]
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

fn bad_offer(frame: &mut OffscreenFrame, draw: &Record) -> Vec<Record> {
    let Record::CameraRender { target: source, .. } = *draw else {
        unreachable!()
    };
    let first = mismatched_copy(frame, source, TextureId(91));
    let second = mismatched_copy(frame, source, TextureId(92));
    vec![draw.clone(), first, draw.clone(), second, draw.clone()]
}

fn assert_three_draws(built: &Built) {
    let (operations, kept) = built.result.as_ref().expect("the segment builds");
    assert_eq!(*kept, 3);
    let draws = operations.camera_draws();
    assert_eq!(draws.len(), 3);
    assert!(
        draws
            .iter()
            .all(|draw| draw.drawn == 1 && draw.left_out() == 0)
    );
}

fn assert_reuse(built: &Built, expected: (u64, u64), what: &str) {
    assert!(
        built.report.failures.is_empty(),
        "{what}: {:?}",
        built.report.failures
    );
    assert_eq!(built.report.phases.refusals, 0, "{what}");
    assert_three_draws(built);
    assert_eq!((built.selected, built.reused), expected, "{what}");
}

fn field<'a>(detail: &'a str, key: &str) -> Option<&'a str> {
    detail.split_ascii_whitespace().find_map(|word| {
        let (name, value) = word.split_once('=')?;
        (name == key).then_some(value)
    })
}

fn probe_refusals(
    host: &mut OffscreenHost,
    frame: &mut OffscreenFrame,
    records: &[Record],
) -> Vec<(Option<usize>, OffscreenError)> {
    let mut probe_frame = frame.clone();
    probe_frame.records = records.to_vec();
    let outcome = host.state.build_offer(
        &mut host.runtime,
        &host.arena,
        &probe_frame,
        BuildOffer {
            kind: BuildKind::Sync,
            record_offset: 11,
            retain_selections: true,
            ..BuildOffer::default()
        },
        None,
    );
    let Err(first) = outcome else {
        panic!("the disposable probe fixture must refuse: {records:?}");
    };
    let mut outcome = probe_frame.clone();
    outcome
        .records
        .remove(first.record.expect("first refusal names a record"));
    let second = host
        .state
        .build_offer(
            &mut host.runtime,
            &host.arena,
            &outcome,
            BuildOffer {
                kind: BuildKind::Sync,
                record_offset: 11,
                retain_selections: true,
                ..BuildOffer::default()
            },
            None,
        )
        .err()
        .expect("the second probe must refuse after local removal");
    vec![(first.record, first.error), (second.record, second.error)]
}

#[test]
fn two_isolated_copy_refusals_keep_three_draw_selections() {
    let (_directory, mut host, mut frame, draw) = fixture();
    let seed = build(&mut host, &mut frame, good_offer(&draw));
    assert_reuse(&seed, (3, 0), "cold seed");
    let control = build(&mut host, &mut frame, good_offer(&draw));
    assert_reuse(&control, (0, 3), "independent unchanged control");

    let profile = crate::update_timing::Profile::begin().unwrap();
    let bad_records = bad_offer(&mut frame, &draw);
    let bad = build(&mut host, &mut frame, bad_records);
    let (rows, dropped) = profile.finish();
    let retry = build(&mut host, &mut frame, good_offer(&draw));
    assert_eq!(dropped, 0);
    let offers: Vec<_> = rows
        .iter()
        .filter(|row| row.stage == "offscreen_build_metrics")
        .map(|row| row.detail.as_deref().unwrap())
        .collect();
    let [row] = offers.as_slice() else {
        panic!("expected one successful bad-offer row: {offers:?}");
    };
    assert_eq!(field(row, "records_planned"), Some("3"), "{row}");
    assert_eq!(field(row, "draws_planned"), Some("3"), "{row}");
    assert_eq!(field(row, "list_runs"), Some("-"), "{row}");

    assert_three_draws(&bad);
    assert_eq!(bad.report.failures.len(), 1, "{:?}", bad.report.failures);
    assert_eq!(
        bad.report.failures.get("record:CopyTexture:CopyMismatch"),
        Some(&2)
    );
    assert_eq!(
        (bad.report.phases.refusals, bad.report.phases.probes),
        (1, 2)
    );

    assert_reuse(&retry, (0, 3), "aligned good offer after recovery");
    assert_eq!((bad.selected, bad.reused), (0, 6), "bad offer reuse counts");
}

#[test]
fn refusal_record_indices_are_local_after_compaction() {
    let (_directory, mut host, mut frame, draw) = fixture();
    let bad_records = bad_offer(&mut frame, &draw);
    let refusals = probe_refusals(&mut host, &mut frame, &bad_records);
    assert_eq!(refusals.len(), 2);
    assert_eq!((refusals[0].0, refusals[1].0), (Some(1), Some(2)));
    assert!(
        matches!(
            refusals[0].1,
            OffscreenError::CopyMismatch {
                to: TextureId(91),
                ..
            }
        ),
        "{:?}",
        refusals[0].1
    );
    assert!(
        matches!(
            refusals[1].1,
            OffscreenError::CopyMismatch {
                to: TextureId(92),
                ..
            }
        ),
        "{:?}",
        refusals[1].1
    );
}

#[path = "unnamed_recovery_test.rs"]
mod unnamed_recovery_test;
