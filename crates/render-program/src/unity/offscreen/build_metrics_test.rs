use std::time::Duration;

use super::{BuildMetrics, ListPlanKind};

#[test]
fn list_plan_metrics_accumulate_exclusive_time_and_calls_by_kind() {
    let metrics = BuildMetrics::default();
    metrics.record_list_plan(
        ListPlanKind::Renderer,
        Duration::from_nanos(17),
        Duration::from_nanos(5),
    );
    metrics.record_list_plan(
        ListPlanKind::Mesh,
        Duration::from_nanos(29),
        Duration::from_nanos(11),
    );
    metrics.record_list_plan(
        ListPlanKind::Renderer,
        Duration::from_nanos(7),
        Duration::from_nanos(0),
    );

    assert_eq!(
        metrics.renderer_list_plan_ns.get(),
        Duration::from_nanos(19)
    );
    assert_eq!(metrics.mesh_list_plan_ns.get(), Duration::from_nanos(18));
    assert_eq!(metrics.renderer_list_plan_calls.get(), 2);
    assert_eq!(metrics.mesh_list_plan_calls.get(), 1);
}

#[test]
fn list_plan_exclusive_time_saturates_when_nested_packing_is_larger() {
    let metrics = BuildMetrics::default();
    metrics.record_list_plan(
        ListPlanKind::Mesh,
        Duration::from_nanos(3),
        Duration::from_nanos(8),
    );

    assert_eq!(metrics.mesh_list_plan_ns.get(), Duration::ZERO);
    assert_eq!(metrics.mesh_list_plan_calls.get(), 1);
}

#[test]
fn replay_hits_do_not_count_a_list_build_attempt() {
    let metrics = BuildMetrics::default();
    {
        let _span = super::ListPlanSpan::start(&metrics, ListPlanKind::Renderer);
    }

    assert_eq!(metrics.renderer_list_plan_ns.get(), Duration::ZERO);
    assert_eq!(metrics.renderer_list_plan_calls.get(), 0);
}

#[test]
fn a_list_build_attempt_is_counted_after_record_finish() {
    let metrics = BuildMetrics::default();
    let span = super::ListPlanSpan::start(&metrics, ListPlanKind::Mesh);
    metrics.pack_constants.set(Duration::from_secs(60));
    span.finish_on_miss();

    assert_eq!(metrics.mesh_list_plan_ns.get(), Duration::ZERO);
    assert_eq!(metrics.mesh_list_plan_calls.get(), 1);
}
