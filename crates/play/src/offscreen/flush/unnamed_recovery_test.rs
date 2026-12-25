use std::sync::Arc;

use worldrunner_render_program::ids::TextureId;

use super::{Record, build, fixture, mismatched_copy};

fn two_draws(draw: &Record) -> Vec<Record> {
    vec![draw.clone(), Record::Globals(Arc::default()), draw.clone()]
}

fn unnamed_bad_offer(frame: &mut super::super::OffscreenFrame, draw: &Record) -> Vec<Record> {
    let Record::CameraRender { target: source, .. } = *draw else {
        unreachable!()
    };
    let bad_copy = mismatched_copy(frame, source, TextureId(91));
    let mut unsupported = frame
        .render_textures
        .iter()
        .find(|spec| spec.id == source)
        .unwrap()
        .clone();
    unsupported.id = TextureId(92);
    unsupported.graphics_format = 7;
    frame.render_textures.push(unsupported);
    vec![draw.clone(), bad_copy, draw.clone()]
}

fn assert_two_draws(built: &super::Built, label: &str) {
    let (operations, kept) = built.result.as_ref().expect("offer builds");
    assert_eq!(*kept, 2, "{label} kept records");
    let draws = operations.camera_draws();
    assert_eq!(draws.len(), 2, "{label} draw count");
    assert!(
        draws
            .iter()
            .all(|draw| draw.drawn == 1 && draw.left_out() == 0),
        "{label} draw outcomes: {draws:?}"
    );
}

fn assert_unnamed_refusals(built: &super::Built, label: &str) {
    assert_eq!(
        built.report.failures.len(),
        2,
        "{label}: {:?}",
        built.report.failures
    );
    assert_eq!(
        built.report.failures.get("rendertexture:UnsupportedFormat"),
        Some(&1),
        "{label}: {:?}",
        built.report.failures
    );
    assert_eq!(
        built.report.failures.get("record:CopyTexture:CopyMismatch"),
        Some(&1),
        "{label}: {:?}",
        built.report.failures
    );
    assert_eq!(built.report.phases.refusals, 1, "{label}");
    assert_eq!(
        built.report.phases.probes, 6,
        "{label}: three texture specs and three records"
    );
}

fn assert_clean_build(built: &super::Built, label: &str, expected: (u64, u64)) {
    assert_two_draws(built, label);
    assert!(
        built.report.failures.is_empty(),
        "{label} failures: {:?}",
        built.report.failures
    );
    assert_eq!(built.report.phases.refusals, 0, "{label} refusals");
    assert_eq!((built.selected, built.reused), expected, "{label}");
}

fn assert_recovery_and_clean(
    recovery: &super::Built,
    clean: &super::Built,
    expected: ((u64, u64), (u64, u64)),
) {
    assert_two_draws(recovery, "recovery offer");
    assert_unnamed_refusals(recovery, "unnamed recovery");
    assert_clean_build(clean, "clean offer", expected.1);
    assert_eq!(
        (recovery.selected, recovery.reused),
        expected.0,
        "recovery counts"
    );
}

fn recover_and_check(seed: bool, expected: ((u64, u64), (u64, u64))) {
    let (_directory, mut host, mut frame, draw) = fixture();
    if seed {
        let seed = build(&mut host, &mut frame, two_draws(&draw));
        assert_clean_build(&seed, "cold two-draw seed", (2, 0));
        let unchanged = build(&mut host, &mut frame, two_draws(&draw));
        assert_clean_build(&unchanged, "unchanged two-draw control", (0, 2));
    }

    let bad_records = unnamed_bad_offer(&mut frame, &draw);
    assert_eq!(frame.render_textures.len(), 3, "recovery texture specs");
    let recovery = build(&mut host, &mut frame, bad_records);
    frame
        .render_textures
        .retain(|spec| spec.id != TextureId(92));
    let clean = build(&mut host, &mut frame, two_draws(&draw));
    assert_recovery_and_clean(&recovery, &clean, expected);
}

#[test]
fn unnamed_texture_then_record_refusals_prune_only_the_copy() {
    let (_directory, mut host, mut frame, draw) = fixture();
    let bad_records = unnamed_bad_offer(&mut frame, &draw);
    assert_eq!(frame.render_textures.len(), 3, "recovery texture specs");
    let bad = build(&mut host, &mut frame, bad_records);

    assert_two_draws(&bad, "unnamed recovery");
    assert_unnamed_refusals(&bad, "unnamed recovery");
}

#[test]
fn unnamed_recovery_reuses_the_original_draw_slots() {
    recover_and_check(true, ((2, 2), (0, 2)));
}

#[test]
fn unnamed_cold_recovery_compacts_before_the_aligned_clean_offer() {
    recover_and_check(false, ((4, 0), (0, 2)));
}
