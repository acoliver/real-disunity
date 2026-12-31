//! Same-frame captures of frames whose route writes the frame's depth in the prefix.
use super::super::deferred_gbuffer::ALBEDO;
use super::super::deferred_prefix_writer::Fixture;
use super::normals::{Kind, albedo, shared_frame};
use super::prefix::{assert_products, fitted_draw, fitted_settings};
use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Captures one fitted frame and returns the route's albedo and the submitted plans.
fn captured_frame(
    context: &GpuContext,
    kind: Kind,
) -> (
    Vec<[u8; 4]>,
    Vec<crate::compositor::plan_trace::SubmittedPlan>,
) {
    let checked = Arc::new(AtomicBool::new(false));
    let mut frame = shared_frame(
        context,
        super::super::deferred_depth_pixels::Members::NO_CARD,
        kind,
        &Arc::new(AtomicBool::new(true)),
        &checked,
    );
    frame
        .scene
        .set_depth_fitting(context, Some(fitted_settings()))
        .expect("enable fitting");
    frame.split_expected.store(true, Ordering::SeqCst);
    let result = fitted_draw(&mut frame, context, true);
    assert!(
        result.is_ok(),
        "borrowed-suffix capture must draw: {result:?}"
    );
    let plans = crate::compositor::plan_trace::take();
    assert!(
        checked.load(Ordering::SeqCst),
        "the ordinary feature must have checked the frame's reads"
    );
    assert_products(&mut frame, context, true);
    (albedo(context, &mut frame), plans)
}

#[test]
fn frame_depth_capture_borrowed_suffix() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let context = super::super::context();
    let (expected, _) = captured_frame(&context, Kind::Normals);
    let (actual, plans) = captured_frame(&context, Kind::NormalsThenSuffix);
    for plan in &plans {
        let suffix: Vec<_> = plan
            .passes
            .iter()
            .filter(|pass| pass.starts_with("Game(normals/suffix-albedo)#0 "))
            .collect();
        assert_eq!(
            suffix.len(),
            usize::from(!plan.prefix),
            "only the full plan lists the suffix write: {plan:?}"
        );
        assert!(
            suffix.iter().all(|pass| pass.contains("albedo:L")),
            "the suffix write must load the route's albedo: {suffix:?}"
        );
    }
    assert!(
        plans.iter().any(|plan| !plan.prefix),
        "the capture must submit a full plan"
    );
    assert_eq!(
        actual, expected,
        "a suffix pass without draws must preserve the route's albedo"
    );
}

#[test]
fn frame_depth_capture_without_game_features() {
    let _session = crate::test_support::SceneTestSession::acquire();
    let mut fixture = Fixture::shared(false);
    let result = fixture.frame_result(&super::super::view(), true);
    assert!(
        result.is_ok(),
        "capture without game features must render: {:?}",
        result.err()
    );
    assert!(
        result.unwrap().0.contains(&ALBEDO),
        "same-frame capture without game features must draw the route"
    );
}
